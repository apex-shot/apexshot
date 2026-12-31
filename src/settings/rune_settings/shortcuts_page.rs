//! Recording a shortcut: the card that listens for the keys, and the key caps
//! a shortcut is shown with. What the keys are called and which of them count
//! is decided by the GTK page's code.

use rune::{col, el, row, Color, Direction, El, Key, KeyEvent, Tx};

use super::controls::{button, field_fill, ink, styled, RADIUS};
use super::pages::{self, SetShortcut};
use super::view::INSET;
use super::{Page, State};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::t;
use crate::rune_ui::{glyph, Glyph};
use crate::settings::shortcuts::{handle_shortcut_key, ShortcutKeyOutcome};

/// Why the global shortcuts are not all working, where the platform can tell.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct ShortcutHealth {
    /// The notice's heading and explanation; None when all is well.
    pub notice: Option<(String, String)>,
    /// Row ids, and why each shortcut could not be registered.
    pub issues: Vec<(&'static str, String)>,
    /// Rows still on an old default that is taken, and the one to move to.
    pub replacements: Vec<(&'static str, &'static str)>,
}

impl ShortcutHealth {
    pub(super) fn issue(&self, row: &str) -> Option<&str> {
        self.issues
            .iter()
            .find(|(id, _)| *id == row)
            .map(|(_, reason)| reason.as_str())
    }
}

/// The shortcut being recorded.
pub(super) struct Capture {
    pub row: &'static str,
    title: String,
    set: SetShortcut,
    /// The keys pressed so far, empty to remove the shortcut.
    captured: Option<String>,
}

/// A character's name as GTK spells it, so both windows write the same label.
fn character_name(character: char) -> String {
    let name = match character {
        ' ' => "space",
        ',' => "comma",
        '.' => "period",
        '-' => "minus",
        '=' => "equal",
        '+' => "plus",
        ';' => "semicolon",
        '\'' => "apostrophe",
        '/' => "slash",
        '\\' => "backslash",
        '[' => "bracketleft",
        ']' => "bracketright",
        '`' => "grave",
        other => return other.to_string(),
    };
    name.to_string()
}

/// GTK's name for a key. `base` is what the key types with nothing held, so
/// Shift+4 stays a 4.
pub(super) fn key_name(key: &Key, base: Option<char>) -> Option<String> {
    let name = match key {
        Key::Text(text) => return Some(character_name(base.or_else(|| text.chars().next())?)),
        Key::Command(character) => return Some(character_name(base.unwrap_or(*character))),
        Key::Function(number) => return Some(format!("F{number}")),
        Key::Escape => "Escape",
        Key::Backspace => "BackSpace",
        Key::Enter => "Return",
        Key::Tab => "Tab",
        Key::Delete => "Delete",
        Key::Insert => "Insert",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "Page_Up",
        Key::PageDown => "Page_Down",
        Key::Left => "Left",
        Key::Right => "Right",
        Key::Up => "Up",
        Key::Down => "Down",
        Key::PrintScreen => "Print",
        Key::Pause => "Pause",
        Key::ContextMenu => "Menu",
        _ => return None,
    };
    Some(name.to_string())
}

impl State {
    /// Ask the platform how the shortcuts are doing.
    pub(super) fn read_health(&mut self) -> bool {
        match (self.services.shortcut_health)(&self.config) {
            Some(health) if health != self.health => {
                self.health = health;
                true
            }
            _ => false,
        }
    }

    /// Move every row still on a taken default to its replacement.
    fn use_replacements(&mut self, tx: &mut Tx) {
        let rows: Vec<pages::Row> = pages::sections(Page::Shortcuts, &self.config, &self.desktop)
            .into_iter()
            .flat_map(|section| section.rows)
            .collect();
        for (id, keys) in std::mem::take(&mut self.health.replacements) {
            let set = rows.iter().find(|row| row.id == id).map(|row| &row.control);
            if let Some(&pages::Control::Shortcut { set, .. }) = set {
                self.edit((id, ""), tx, move |config| set(config, keys.to_string()));
            }
        }
    }

    /// Open the card for a row, with the global hotkeys paused so the keys
    /// reach this window.
    pub(super) fn record_shortcut(&mut self, row: &'static str, title: String, set: SetShortcut) {
        (self.services.suppress_hotkeys)(true);
        self.menu = None;
        self.search = None;
        self.capture = Some(Capture {
            row,
            title,
            set,
            captured: None,
        });
    }

    pub(super) fn end_capture(&mut self) {
        if self.capture.take().is_some() {
            (self.services.suppress_hotkeys)(false);
        }
    }

    fn apply_capture(&mut self, tx: &mut Tx) {
        let Some(capture) = &self.capture else {
            return;
        };
        let (row, set) = (capture.row, capture.set);
        let Some(keys) = capture.captured.clone() else {
            return;
        };
        self.edit((row, ""), tx, move |config| set(config, keys.clone()));
        self.end_capture();
    }

    /// Every key while the card is open belongs to it.
    pub(super) fn captured_key(&mut self, event: &KeyEvent, base: Option<char>) -> bool {
        if self.capture.is_none() {
            return false;
        }
        if event.key == Key::Escape {
            self.end_capture();
            return true;
        }
        let Some(name) = key_name(&event.key, base) else {
            return true;
        };
        let mods = event.mods;
        let outcome = handle_shortcut_key(true, &name, mods.ctrl, mods.alt, mods.shift, mods.logo);
        if let Some(capture) = &mut self.capture {
            match outcome {
                ShortcutKeyOutcome::Capture { label, .. } => capture.captured = Some(label),
                ShortcutKeyOutcome::Disable => capture.captured = Some(String::new()),
                ShortcutKeyOutcome::Ignore => {}
            }
        }
        true
    }
}

/// The notice over the page when shortcuts are not all registered.
pub(super) fn health_notice(s: &State, th: &Theme) -> Option<El> {
    let (title, detail) = s.health.notice.as_ref()?;
    let mut line = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(th))
        .child(glyph(Glyph::TriangleAlert, 16.0, th.danger))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(styled(title.clone(), 12.5, 600.0, th.text).wrap())
                .child(styled(detail.clone(), 12.0, 400.0, th.text_secondary).wrap()),
        );
    if !s.health.replacements.is_empty() {
        line = line.child(
            // Named for the shell that offers it, as the classic window does.
            button("shortcut-defaults", "Use Windows defaults", false, true, th)
                .on_press(|s: &mut State, tx: &mut Tx| s.use_replacements(tx)),
        );
    }
    Some(
        col()
            .key("shortcut-health")
            .w_full()
            .px(INSET)
            .pb(16.0)
            .child(line),
    )
}

/// A shortcut as key caps. `large` is the size used on the card.
pub(super) fn keys(shortcut: &str, large: bool, th: &Theme) -> El {
    let (height, size, pad) = if large {
        (34.0, 14.0, 12.0)
    } else {
        (22.0, 11.5, 7.0)
    };
    // A combination reads left to right in every language.
    let mut caps = row().gap(4.0).items_center().dir(Direction::Ltr);
    for part in shortcut.split('+').filter(|part| !part.is_empty()) {
        caps = caps.child(
            el().h(height)
                .min_w(height)
                .px(pad)
                .radius(if large { 7.0 } else { 5.0 })
                .fill(ink(th).alpha(0.07))
                .border(1.0, ink(th).alpha(0.12))
                .center()
                .child(styled(part, size, 600.0, th.text)),
        );
    }
    caps
}

/// The card over the window while a shortcut is recorded.
pub(super) fn card(s: &State, th: &Theme) -> Option<El> {
    let capture = s.capture.as_ref()?;
    let shown = match capture.captured.as_deref() {
        None => col().child(glyph(Glyph::Keyboard, 30.0, th.text_muted)),
        Some("") => col().child(styled(
            t("Shortcut will be disabled"),
            13.0,
            500.0,
            th.text_secondary,
        )),
        Some(shortcut) => col().child(keys(shortcut, true, th)),
    };
    let ready = capture.captured.is_some();
    let mut set = button("shortcut-set", &t("Set"), true, ready, th);
    if ready {
        set = set.on_press(|s: &mut State, tx: &mut Tx| s.apply_capture(tx));
    }
    let panel = col()
        .key("shortcut-card")
        .role("dialog")
        .label(t("Set Shortcut"))
        .w(420.0)
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(16.0, 48.0, th.shadow)
        .child(
            col()
                .gap(3.0)
                .child(styled(t("Set Shortcut"), 15.0, 600.0, th.text))
                .child(styled(
                    capture.title.clone(),
                    12.5,
                    400.0,
                    th.text_secondary,
                )),
        )
        .child(
            shown
                .key("shortcut-keys")
                .w_full()
                .h(88.0)
                .items_center()
                .justify_center()
                .radius(RADIUS + 4.0)
                .fill(field_fill(th)),
        )
        .child(
            styled(
                t("Press Esc to cancel or Backspace to disable the keyboard shortcut"),
                12.0,
                400.0,
                th.text_muted,
            )
            .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(
                    button("shortcut-cancel", &t("Cancel"), false, true, th)
                        .on_press(|s: &mut State, _: &mut Tx| s.end_capture()),
                )
                .child(set),
        )
        .modal(true, |s: &mut State| s.end_capture());
    Some(
        col()
            .key("shortcut-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.55))
            .items_center()
            .justify_center()
            .child(panel),
    )
}
