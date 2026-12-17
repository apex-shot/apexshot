// SPDX-License-Identifier: AGPL-3.0-or-later

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Clutter from 'gi://Clutter';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {PreviewStacker} from './preview-stacking.js';
import {ShellOverlayService} from './shell-overlay.js';
import {WindowListService} from './window-list.js';

// GNOME does not dispatch desktop custom bindings during a panel menu's
// modal grab. Match only ApexShot's configured capture keys on that menu.
function matchesBinding(binding, event) {
    const parts = binding.toLowerCase().split('>');
    const key = parts.pop();
    if (!key)
        return false;
    const m = Clutter.ModifierType;
    const modifiers = new Map([
        ['<ctrl', m.CONTROL_MASK], ['<control', m.CONTROL_MASK],
        ['<primary', m.CONTROL_MASK], ['<shift', m.SHIFT_MASK],
        ['<alt', m.MOD1_MASK], ['<super', m.SUPER_MASK], ['<meta', m.META_MASK],
    ]);
    if (parts.some(part => !modifiers.has(part)))
        return false;
    const mask = m.CONTROL_MASK | m.SHIFT_MASK | m.MOD1_MASK | m.SUPER_MASK | m.META_MASK;
    let state = event.get_state();
    if (state & m.MOD4_MASK)
        state |= m.SUPER_MASK;
    if ((state & mask) !== parts.reduce((flags, part) => flags | modifiers.get(part), 0))
        return false;
    const symbol = event.get_key_symbol();
    if (key.length === 1)
        return String.fromCodePoint(Clutter.keysym_to_unicode(symbol)).toLowerCase() === key;
    const name = binding.slice(binding.lastIndexOf('>') + 1);
    return symbol === Clutter[`KEY_${name}`];
}

export default class ApexShotExtension extends Extension {
    enable() {
        const address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, null);
        this._dbusConnection = Gio.DBusConnection.new_for_address_sync(address,
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
            Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
            null,
            null);
        this._dbusConnection.set_exit_on_close(false);

        this._previewStacker = new PreviewStacker();
        this._previewStacker.enable(this._dbusConnection);

        this._shellOverlay = new ShellOverlayService(this._previewStacker);
        this._shellOverlay.enable(this._dbusConnection);

        this._windowList = new WindowListService(this._previewStacker);
        this._windowList.enable(this._dbusConnection);
        this._enablePanelCapture();
    }

    _enablePanelCapture() {
        this._panelHandlers = [];
        const schema = 'org.gnome.settings-daemon.plugins.media-keys';
        const schemas = Gio.SettingsSchemaSource.get_default();
        if (!schemas?.lookup(schema, true) || !schemas.lookup(`${schema}.custom-keybinding`, true))
            return;
        const settings = new Gio.Settings({schema_id: schema});
        const targets = ['crosshair', 'area', 'screen'].map(type => {
            const path = '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/' +
                `apexshot-capture-${type}/`;
            const shortcut = new Gio.Settings({schema_id: `${schema}.custom-keybinding`, path});
            return {type, path, shortcut};
        });
        for (const button of [Main.panel.statusArea.quickSettings, Main.panel.statusArea.dateMenu]) {
            const menu = button?.menu;
            if (!menu)
                continue;
            const id = menu.actor.connect('captured-event', (_actor, event) => {
                if (!menu.isOpen || Main.actionMode !== Shell.ActionMode.POPUP ||
                    Main.sessionMode.isLocked || event.type() !== Clutter.EventType.KEY_PRESS)
                    return Clutter.EVENT_PROPAGATE;
                const paths = settings.get_strv('custom-keybindings');
                const target = targets.find(({path, shortcut}) => paths.includes(path) &&
                    matchesBinding(shortcut.get_string('binding'), event));
                if (!target)
                    return Clutter.EVENT_PROPAGATE;
                if (event.get_flags() & Clutter.EventFlags.FLAG_REPEATED)
                    return Clutter.EVENT_STOP;
                try {
                    // Use the normal shortcut entry point, including daemon recovery.
                    // Never evaluate a command string from the settings database.
                    Gio.Subprocess.new(['apexshot', 'capture', target.type], Gio.SubprocessFlags.NONE);
                    if (target.type !== 'screen') {
                        this._pendingMenu = menu;
                        this._menuDeadline = GLib.get_monotonic_time() + 5_000_000;
                    }
                } catch (error) {
                    console.warn(`ApexShot: could not start capture: ${error.message}`);
                    return Clutter.EVENT_PROPAGATE;
                }
                return Clutter.EVENT_STOP;
            });
            this._panelHandlers.push([menu.actor, id]);
            const closed = menu.connect('open-state-changed', (_menu, open) => {
                if (!open && this._pendingMenu === menu)
                    this._pendingMenu = null;
            });
            this._panelHandlers.push([menu, closed]);
        }
        this._readySignal = this._dbusConnection.signal_subscribe(null,
            'org.apexshot.TrackedWindow', 'SelectionReady', '/org/apexshot/TrackedWindow',
            null, Gio.DBusSignalFlags.NONE, () => {
                const menu = this._pendingMenu;
                this._pendingMenu = null;
                // Keep the menu in the frozen pixels, not above the selector.
                if (menu?.isOpen && GLib.get_monotonic_time() <= this._menuDeadline)
                    menu.close(false);
            });
    }

    disable() {
        for (const [object, id] of this._panelHandlers ?? [])
            object.disconnect(id);
        this._panelHandlers = [];
        this._pendingMenu = null;
        if (this._readySignal) {
            this._dbusConnection.signal_unsubscribe(this._readySignal);
            this._readySignal = 0;
        }

        this._windowList?.disable();
        this._windowList = null;

        this._shellOverlay?.disable();
        this._shellOverlay = null;

        this._previewStacker?.disable();
        this._previewStacker = null;

        if (this._dbusConnection) {
            this._dbusConnection.close_sync(null);
            this._dbusConnection = null;
        }
    }
}
