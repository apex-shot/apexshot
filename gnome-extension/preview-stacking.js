// SPDX-License-Identifier: AGPL-3.0-or-later

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const DBUS_PATH = '/org/apexshot/TrackedWindow';
const DBUS_INTERFACE = 'org.apexshot.TrackedWindow';
const EXPECTED_WINDOW_TTL_US = 5 * 1000 * 1000;
const TRACKED_WINDOW_IDENTITIES = {
    preview: {namespace: 'apexshot-capture-preview'},
    'annotate-editor': {namespace: 'apexshot-annotate-editor'},
    'capture-overlay': {namespace: 'screenshot'},
};

function windowApplicationIds(window) {
    const identities = [];
    for (const method of ['get_gtk_application_id', 'get_wm_class']) {
        if (typeof window[method] !== 'function')
            continue;
        const identity = window[method]();
        if (identity && !identities.includes(identity))
            identities.push(identity);
    }
    return identities;
}

function isFlatpakApplicationId(appId) {
    return appId === 'org.apexshot.ApexShot' || appId === 'org.apexshot.ApexShot.Dev';
}

/// Resolve sandbox windows by stable app ID and title while preserving native PID matching.
export function findTrackedWindow(candidates, tracked) {
    const expected = TRACKED_WINDOW_IDENTITIES[tracked.role];
    if (!expected || !tracked.title || tracked.namespace !== expected.namespace)
        return null;

    if (!tracked.appId) {
        const byPid = candidates.filter(window => window.get_pid() === tracked.pid);
        if (byPid.length === 1)
            return byPid[0];
        if (byPid.length > 1) {
            const exact = byPid.filter(window => window.get_title() === tracked.title);
            return exact.length === 1 ? exact[0] : null;
        }
        const byTitle = candidates.filter(window => window.get_title() === tracked.title);
        return byTitle.length === 1 ? byTitle[0] : null;
    }

    const byTitle = candidates.filter(window => window.get_title() === tracked.title);
    if (byTitle.length === 0)
        return null;

    const byAppId = byTitle.filter(window => windowApplicationIds(window).includes(tracked.appId));
    if (byAppId.length === 1)
        return byAppId[0];
    if (byAppId.length > 1 && !isFlatpakApplicationId(tracked.appId)) {
        const byPid = byAppId.filter(window => window.get_pid() === tracked.pid);
        if (byPid.length === 1)
            return byPid[0];
    }
    if (byAppId.length > 0 || byTitle.some(window => windowApplicationIds(window).length > 0))
        return null;

    return byTitle.length === 1 ? byTitle[0] : null;
}

/// Drop a raise request the compositor put on one of our windows.
///
/// Mutter denies a new card focus and asks for attention instead, which the
/// shell turns into a "ready" notification. Clearing the request removes it;
/// the shell's handler runs before ours, so it reacts within the same signal
/// emission and the banner never renders.
/// Exported for unit tests.
export function clearAttention(window) {
    if (!window || (!window.demands_attention && !window.urgent))
        return false;
    if (typeof window.unset_demands_attention !== 'function')
        return false;

    window.unset_demands_attention();
    return true;
}

/// Keeps ApexShot's own preview and editor windows above other windows.
///
/// ApexShot announces each window it opens over the session bus, because a
/// Wayland client cannot raise itself. Windows are matched by PID and title,
/// then pinned with `make_above()` for as long as ApexShot tracks them.
/// Keep a tracked MetaWindow in the always-on-top layer.
/// Exported for unit tests.
export function applyAlwaysOnTop(window) {
    if (!window)
        return false;
    if (typeof window.get_compositor_private === 'function' && !window.get_compositor_private())
        return false;

    if (window.minimized && typeof window.unminimize === 'function')
        window.unminimize();
    if (!window.above && typeof window.make_above === 'function')
        window.make_above();
    // Restack inside the above layer so a newly focused window cannot cover us
    // without Mutter unsetting the above flag.
    if (typeof window.raise === 'function')
        window.raise();
    return true;
}

export class PreviewStacker {
    constructor() {
        // trackedId -> {identity, window, signalIds}
        this._tracked = new Map();
        // trackedId -> identity, waiting for their MetaWindow to appear
        this._pending = new Map();
        this._captureUiWindows = new WeakSet();
        this._connection = null;
        this._subscriptionId = 0;
        this._windowCreatedId = 0;
        this._focusWindowId = 0;
        // MetaWindow -> handler id for windows we watch for a late title
        this._titleWatchers = new Map();
        // Quick Access windows announced before they mapped
        this._expectedWindows = [];
        this._demandsAttentionId = 0;
        this._urgentWindowId = 0;
    }

    isCaptureUiWindow(metaWindow) {
        return Boolean(metaWindow && this._captureUiWindows.has(metaWindow));
    }

    registerCaptureUiWindow(metaWindow) {
        if (metaWindow)
            this._captureUiWindows.add(metaWindow);
        // The window may have demanded attention before we identified it.
        clearAttention(metaWindow);
    }

    /// Remember the window a Quick Access card is about to map. The card
    /// announces itself right after showing, so the attention request can
    /// arrive before any tracked or registered identity covers it.
    expectCaptureUiWindow({appId, title, pid}) {
        const now = GLib.get_monotonic_time();
        this._expectedWindows = this._expectedWindows.filter(entry => entry.until > now);
        this._expectedWindows.push({
            appId: appId || '',
            title,
            pid,
            until: now + EXPECTED_WINDOW_TTL_US,
        });
    }

    enable(connection) {
        this._connection = connection;
        this._subscriptionId = connection.signal_subscribe(
            null,
            DBUS_INTERFACE,
            null,
            DBUS_PATH,
            null,
            Gio.DBusSignalFlags.NONE,
            (connection, sender, path, iface, signal, params) => {
                if (signal === 'TrackedWindowOpened') {
                    const values = params.recursiveUnpack();
                    const [trackedId, pid, title, role, namespace] = values;
                    const appId = typeof values[5] === 'string' ? values[5] : '';
                    this._onOpened(trackedId, pid, title, role, namespace, appId);
                } else if (signal === 'TrackedWindowClosed') {
                    const [trackedId] = params.recursiveUnpack();
                    this._onClosed(trackedId);
                }
            });

        this._windowCreatedId = global.display.connect('window-created',
            (display, window) => this._onWindowCreated(window));
        this._focusWindowId = global.display.connect('notify::focus-window',
            () => this._raiseTracked());
        this._demandsAttentionId = global.display.connect('window-demands-attention',
            (display, window) => this._onDemandsAttention(window));
        this._urgentWindowId = global.display.connect('window-marked-urgent',
            (display, window) => this._onDemandsAttention(window));
    }

    disable() {
        if (this._subscriptionId) {
            this._connection.signal_unsubscribe(this._subscriptionId);
            this._subscriptionId = 0;
        }

        if (this._windowCreatedId) {
            global.display.disconnect(this._windowCreatedId);
            this._windowCreatedId = 0;
        }

        if (this._focusWindowId) {
            global.display.disconnect(this._focusWindowId);
            this._focusWindowId = 0;
        }

        if (this._demandsAttentionId) {
            global.display.disconnect(this._demandsAttentionId);
            this._demandsAttentionId = 0;
        }

        if (this._urgentWindowId) {
            global.display.disconnect(this._urgentWindowId);
            this._urgentWindowId = 0;
        }

        for (const [window, handlerId] of this._titleWatchers)
            window.disconnect(handlerId);
        this._titleWatchers.clear();

        for (const trackedId of [...this._tracked.keys()])
            this._release(trackedId);

        this._pending.clear();
        this._expectedWindows = [];
        this._captureUiWindows = new WeakSet();
        this._connection = null;
    }

    _onOpened(trackedId, pid, title, role, namespace, appId) {
        if (this._tracked.has(trackedId) || this._pending.has(trackedId))
            return;

        const identity = {pid, title, role, namespace, appId};
        const window = this._findWindow(identity);
        if (window)
            this._pin(trackedId, identity, window);
        else
            this._pending.set(trackedId, identity);
    }

    _onClosed(trackedId) {
        this._pending.delete(trackedId);
        this._release(trackedId);
    }

    _onDemandsAttention(window) {
        if (!window)
            return;
        if (this.isCaptureUiWindow(window)
            || this._matchesExpectedWindow(window)
            || this._tracksWindow(window))
            clearAttention(window);
    }

    _matchesExpectedWindow(window) {
        const now = GLib.get_monotonic_time();
        this._expectedWindows = this._expectedWindows.filter(entry => entry.until > now);

        const title = typeof window.get_title === 'function' ? window.get_title() : null;
        const pid = typeof window.get_pid === 'function' ? window.get_pid() : null;
        return this._expectedWindows.some(entry =>
            entry.title === title
            && (entry.pid === pid
                || (entry.appId && windowApplicationIds(window).includes(entry.appId))));
    }

    _tracksWindow(window) {
        for (const tracked of this._tracked.values()) {
            if (tracked.window === window || findTrackedWindow([window], tracked.identity) === window)
                return true;
        }

        for (const identity of this._pending.values()) {
            if (findTrackedWindow([window], identity) === window)
                return true;
        }

        return false;
    }

    _onWindowCreated(window) {
        // A newly mapped window can cover an already-tracked preview even when
        // Mutter leaves the `above` flag set. Re-raise first, then try to match
        // any preview that has not found its MetaWindow yet.
        this._raiseTracked();

        if (!window || this._pending.size === 0)
            return;

        if (this._resolvePending())
            return;

        // The title is often set a moment after the window appears, so give
        // this window one more chance to match once it has one.
        const handlerId = window.connect('notify::title', () => {
            this._unwatchTitle(window);
            this._resolvePending();
        });
        this._titleWatchers.set(window, handlerId);
    }

    _unwatchTitle(window) {
        const handlerId = this._titleWatchers.get(window);
        if (!handlerId)
            return;

        window.disconnect(handlerId);
        this._titleWatchers.delete(window);
    }

    _resolvePending() {
        let resolved = false;

        for (const [trackedId, identity] of [...this._pending]) {
            const window = this._findWindow(identity);
            if (!window)
                continue;

            this._pending.delete(trackedId);
            this._pin(trackedId, identity, window);
            resolved = true;
        }

        return resolved;
    }

    _pin(trackedId, identity, window) {
        const signalIds = [
            window.connect('notify::minimized', () => {
                if (!window.minimized)
                    this._raise(window);
            }),
            window.connect('notify::above', () => this._raise(window)),
            window.connect('unmanaged', () => this._release(trackedId)),
        ];

        this._tracked.set(trackedId, {identity, window, signalIds});
        if (identity.role === 'preview' || identity.role === 'capture-overlay')
            this.registerCaptureUiWindow(window);
        this._unwatchTitle(window);
        this._raise(window);
    }

    _release(trackedId) {
        const tracked = this._tracked.get(trackedId);
        if (!tracked)
            return;

        this._tracked.delete(trackedId);

        const {window, signalIds} = tracked;
        for (const signalId of signalIds)
            window.disconnect(signalId);

        if (window.get_compositor_private() && window.above)
            window.unmake_above();
    }

    _raiseTracked() {
        for (const tracked of this._tracked.values())
            this._raise(tracked.window);
    }

    _raise(window) {
        applyAlwaysOnTop(window);
    }

    _findWindow(identity) {
        // A window that already belongs to another tracked id is never a
        // candidate for this one. Two cards share a title, and a card that
        // announces itself before its own window exists would otherwise claim
        // the older card's window by title alone.
        const claimed = new Set();
        for (const tracked of this._tracked.values())
            claimed.add(tracked.window);

        const candidates = [];

        for (const actor of global.get_window_actors()) {
            const window = actor.get_meta_window();
            if (window && !claimed.has(window))
                candidates.push(window);
        }

        return findTrackedWindow(candidates, identity);
    }
}
