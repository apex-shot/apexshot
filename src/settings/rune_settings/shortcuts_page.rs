//! Recording a shortcut: a popover by the row that shows the keys as they are
//! pressed, shakes when a combination is already taken and saves one that is
//! free. What the keys are called and which of them count is decided by the
//! GTK page's code.

use std::f32::consts::PI;
use std::f64::consts::TAU;

use rune::{
    canvas, col, el, row, Color, Cx, Direction, El, Key, KeyEvent, LineCap, Mods, Shape, Tx,
};

use super::controls::{button, field_fill, ink, styled, RADIUS};
use super::pages::{self, Control, SetShortcut};
use super::view::INSET;
use super::{Message, Page, State};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::hotkeys::conflicts::{apexshot_owner, Combo};
use crate::i18n::{t, tfmt};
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

/// The keys, and the popover's padding around them.
const KEY: f32 = 42.0;
const MODIFIER: f32 = 66.0;
const KEY_GAP: f32 = 6.0;
const PAD: f32 = 11.0;
const HEIGHT: f32 = KEY + 3.0 + 2.0 * PAD;
/// The pointer from the popover to its row, and the space beyond it.
const TAIL: f32 = 8.0;
const GAP: f32 = 4.0;
/// The least space left between the popover and the window's edge.
const MARGIN: f32 = 8.0;
/// How long a saved shortcut is shown before the popover leaves.
const SAVED_SECONDS: f64 = 0.9;
const SHAKE_SECONDS: f64 = 0.38;
const SHAKE_POINTS: f64 = 7.0;

/// The shortcut being recorded.
pub(super) struct Capture {
    pub row: &'static str,
    title: String,
    set: SetShortcut,
    /// What the row had when the popover opened.
    current: String,
    /// The modifiers held down now.
    held: Mods,
    state: Recording,
}

enum Recording {
    Waiting,
    /// Taken already: the keys that were tried, who has them, and since when.
    Refused {
        keys: String,
        why: String,
        at: f64,
    },
    /// Saved. The popover leaves at `until`.
    Saved {
        keys: String,
        until: f64,
    },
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

/// The modifiers held, in the order a shortcut names them.
fn held_names(mods: Mods) -> String {
    [
        (mods.ctrl, "Ctrl"),
        (mods.alt, "Alt"),
        (mods.shift, "Shift"),
        (mods.logo, "Super"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect::<Vec<_>>()
    .join("+")
}

/// Every row of the Shortcuts page with what it is set to.
fn rows(s: &State, config: &crate::config::AppConfig) -> Vec<(&'static str, String, String)> {
    pages::sections(Page::Shortcuts, config, &s.desktop)
        .into_iter()
        .flat_map(|section| section.rows)
        .filter_map(|row| match row.control {
            Control::Shortcut { value, .. } => Some((row.id, row.title, value)),
            _ => None,
        })
        .collect()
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

    /// Open the popover for a row, with the global hotkeys paused so the keys
    /// reach this window.
    pub(super) fn record_shortcut(&mut self, row: &'static str, title: String, set: SetShortcut) {
        (self.services.suppress_hotkeys)(true);
        self.menu = None;
        self.search = None;
        let current = rows(self, &self.config)
            .into_iter()
            .find(|(id, _, _)| *id == row)
            .map_or_else(String::new, |(_, _, value)| value);
        self.capture = Some(Capture {
            row,
            title,
            set,
            current,
            held: Mods::default(),
            state: Recording::Waiting,
        });
        let bindings = self.services.desktop_bindings;
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        (self.services.spawn)(Box::new(move || {
            if sender.send(Message::DesktopBindings(bindings())).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    pub(super) fn end_capture(&mut self) {
        if self.capture.take().is_some() {
            (self.services.suppress_hotkeys)(false);
        }
    }

    /// Show the modifiers as they go down.
    pub(super) fn modifiers_changed(&mut self, mods: Mods) {
        let Some(capture) = &mut self.capture else {
            return;
        };
        capture.held = mods;
        let pressing = !held_names(mods).is_empty();
        if pressing && matches!(capture.state, Recording::Refused { .. }) {
            capture.state = Recording::Waiting;
        }
    }

    /// Every key while the popover is open belongs to it.
    pub(super) fn captured_key(
        &mut self,
        event: &KeyEvent,
        base: Option<char>,
        tx: &mut Tx,
    ) -> bool {
        let Some(capture) = &self.capture else {
            return false;
        };
        if event.key == Key::Escape {
            self.end_capture();
            return true;
        }
        if matches!(capture.state, Recording::Saved { .. }) {
            return true;
        }
        let Some(name) = key_name(&event.key, base) else {
            return true;
        };
        let mods = event.mods;
        match handle_shortcut_key(true, &name, mods.ctrl, mods.alt, mods.shift, mods.logo) {
            ShortcutKeyOutcome::Capture { label, .. } => match self.taken(&label) {
                Some(why) => {
                    let at = tx.clock();
                    tx.wake_at(at);
                    if let Some(capture) = &mut self.capture {
                        capture.state = Recording::Refused {
                            keys: label,
                            why,
                            at,
                        };
                    }
                }
                None => self.save_shortcut(label, tx),
            },
            // Removed: there are no keys to show.
            ShortcutKeyOutcome::Disable => {
                self.save_shortcut(String::new(), tx);
                self.end_capture();
            }
            ShortcutKeyOutcome::Ignore => {}
        }
        true
    }

    /// Why `keys` cannot be used for the row being recorded.
    fn taken(&self, keys: &str) -> Option<String> {
        let capture = self.capture.as_ref()?;
        let combo = Combo::parse(keys)?;
        // Pressing what the row already has keeps it.
        if Combo::parse(&capture.current).as_ref() == Some(&combo) {
            return None;
        }
        let mut others = self.config.clone();
        (capture.set)(&mut others, String::new());
        if let Some(action) = apexshot_owner(&others, &combo) {
            let title = rows(self, &others)
                .into_iter()
                .find(|(_, _, value)| Combo::parse(value).as_ref() == Some(&combo))
                .map_or(action, |(_, title, _)| title);
            return Some(tfmt("Already used by {name}", &[("name", &title)]));
        }
        self.desktop_bindings
            .iter()
            .find(|(taken, _)| *taken == combo)
            .map(|(_, name)| tfmt("Your desktop uses this for {name}", &[("name", name)]))
    }

    fn save_shortcut(&mut self, keys: String, tx: &mut Tx) {
        let Some(capture) = &mut self.capture else {
            return;
        };
        let (row, set) = (capture.row, capture.set);
        let until = tx.clock() + SAVED_SECONDS;
        capture.state = Recording::Saved {
            keys: keys.clone(),
            until,
        };
        tx.wake_at(until);
        self.edit((row, ""), tx, move |config| set(config, keys.clone()));
    }

    /// Run the shake, close a saved popover, and hold the desktop's own
    /// shortcuts off while one is being recorded. True when the view changed.
    pub(super) fn run_capture_timers(&mut self, now: f64, tx: &mut Tx) -> bool {
        let recording = self.capture.is_some();
        if recording != self.inhibiting {
            self.inhibiting = recording;
            tx.set_inhibit_shortcuts(recording);
        }
        match self.capture.as_ref().map(|capture| &capture.state) {
            // One frame past the end settles the popover where it started.
            Some(Recording::Refused { at, .. }) if now - at < SHAKE_SECONDS + 0.05 => {
                tx.wake_at(now + 1.0 / 60.0);
                true
            }
            Some(&Recording::Saved { until, .. }) => {
                if now >= until {
                    self.end_capture();
                    true
                } else {
                    tx.wake_at(until);
                    false
                }
            }
            _ => false,
        }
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

/// How far the popover is off its place `seconds` into a refusal.
pub(super) fn shake(seconds: f64) -> f32 {
    if !(0.0..SHAKE_SECONDS).contains(&seconds) {
        return 0.0;
    }
    let left = 1.0 - seconds / SHAKE_SECONDS;
    ((seconds * TAU * 8.0).sin() * left * SHAKE_POINTS) as f32
}

/// A shortcut as the small caps a row shows.
pub(super) fn keys(shortcut: &str, th: &Theme) -> El {
    // A combination reads left to right in every language.
    let mut caps = row().gap(4.0).items_center().dir(Direction::Ltr);
    for part in shortcut.split('+').filter(|part| !part.is_empty()) {
        caps = caps.child(
            el().h(22.0)
                .min_w(22.0)
                .px(7.0)
                .radius(5.0)
                .fill(ink(th).alpha(0.07))
                .border(1.0, ink(th).alpha(0.12))
                .center()
                .child(styled(part, 11.5, 600.0, th.text)),
        );
    }
    caps
}

/// The popover's colours.
struct Look {
    panel: Color,
    edge: Color,
    face: [Color; 2],
    lip: Color,
    ink: Color,
    refused: Color,
    saved: Color,
}

fn look(th: &Theme) -> Look {
    let rgb = Color::srgb;
    let light = th.is_light();
    let (face, lip, ink, refused, saved) = if light {
        (
            [rgb(0xFFFFFF), rgb(0xF4F4F5)],
            rgb(0xBDBEC2),
            rgb(0x55575E),
            rgb(0xC8323D),
            rgb(0x12853F),
        )
    } else {
        (
            [rgb(0x262626), rgb(0x191919)],
            rgb(0x000000),
            rgb(0xB6B6B6),
            rgb(0xFF8F98),
            rgb(0x74D99C),
        )
    };
    Look {
        // The window's own surface, as the other cards have it.
        panel: th.panel,
        edge: th.border_strong,
        face,
        lip,
        ink,
        refused,
        saved,
    }
}

/// The mark in a modifier's corner, drawn so no font has to have it.
fn modifier_mark(name: &str) -> Option<&'static str> {
    match name {
        "Ctrl" => Some("M2.5 7.5L6 4L9.5 7.5"),
        "Alt" => Some("M1.5 3H4.5L8 9H10.5M7 3H10.5"),
        "Shift" => Some("M6 1.5L10.5 6H8.5V10H3.5V6H1.5Z"),
        "Super" => Some("M6 1.5L10.5 6L6 10.5L1.5 6Z"),
        _ => None,
    }
}

fn key_width(name: &str) -> f32 {
    if modifier_mark(name).is_some() {
        MODIFIER
    } else {
        KEY.max(18.0 + 9.0 * name.chars().count() as f32)
    }
}

/// How wide the popover is around `shortcut`.
fn popover_width(shortcut: &str) -> f32 {
    let parts: Vec<&str> = shortcut.split('+').filter(|p| !p.is_empty()).collect();
    let keys: f32 = parts.iter().map(|part| key_width(part)).sum();
    keys + KEY_GAP * parts.len().saturating_sub(1) as f32 + 2.0 * PAD
}

/// A key as it sits on a keyboard: a face lit from above over its lower edge.
fn keycap(name: &str, color: Color, look: &Look) -> El {
    let mut face = col()
        .w(key_width(name))
        .h(KEY)
        .radius(7.0)
        .linear_gradient(PI, [(0.0, look.face[0]), (1.0, look.face[1])])
        .border_gradient(1.0, look.edge, Color::TRANSPARENT);
    face = match modifier_mark(name) {
        // The mark over the name, both in the right-hand corner.
        Some(mark) => {
            let shape = Shape::new()
                .stroke_svg(mark, 1.2, LineCap::Round, color)
                .view_box(12.0, 12.0);
            face.items_end()
                .justify_between()
                .px(8.0)
                .py(6.0)
                .child(canvas(shape).size(11.0, 11.0).inert())
                .child(styled(name.to_lowercase(), 11.0, 500.0, color))
        }
        None => face.center().child(styled(name, 14.0, 500.0, color)),
    };
    col().pb(3.0).radius(8.0).fill(look.lip).child(face)
}

/// The keys the popover shows and their colour; none before anything is held.
fn shown(capture: &Capture, look: &Look) -> Option<(String, Color)> {
    match &capture.state {
        Recording::Waiting => {
            let held = held_names(capture.held);
            (!held.is_empty()).then_some((held, look.ink))
        }
        Recording::Refused { keys, .. } => Some((keys.clone(), look.refused)),
        Recording::Saved { keys, .. } => Some((keys.clone(), look.saved)),
    }
}

/// What the row being recorded says under its title: how to leave, or why the
/// keys were refused.
pub(super) fn recording_line(s: &State, row: &str, th: &Theme) -> Option<(String, Color)> {
    let capture = s.capture.as_ref().filter(|capture| capture.row == row)?;
    Some(match &capture.state {
        Recording::Refused { why, .. } => (why.clone(), th.danger),
        Recording::Waiting | Recording::Saved { .. } => (
            t("Press Esc to cancel or Backspace to disable the keyboard shortcut"),
            th.text_muted,
        ),
    })
}

/// The popover by the row being recorded: only the keys, pointing at their row.
pub(super) fn popover(s: &State, th: &Theme, cx: &mut Cx<State>) -> Option<El> {
    let capture = s.capture.as_ref()?;
    let look = look(th);
    let (shortcut, color) = shown(capture, &look)?;
    let (window_width, window_height) = cx.window_size();
    let [x, y, width, height] = rune::memo::layout_with(capture.row, |rect| rect).unwrap_or([
        window_width / 2.0,
        window_height / 2.0,
        0.0,
        0.0,
    ]);
    let panel_width = popover_width(&shortcut);
    let centre = x + width / 2.0;
    let left = (centre - panel_width / 2.0)
        .min(window_width - panel_width - MARGIN)
        .max(MARGIN);
    // Above the row when there is room, below it when there is not.
    let above = y - GAP - TAIL - HEIGHT >= MARGIN;
    let top = if above {
        y - GAP - TAIL - HEIGHT
    } else {
        y + height + GAP
    };
    let shift = match capture.state {
        Recording::Refused { at, .. } if !cx.system_reduced_motion() => shake(s.clock - at),
        _ => 0.0,
    };

    let mut caps = row().key("shortcut-keys").gap(KEY_GAP).dir(Direction::Ltr);
    for part in shortcut.split('+').filter(|part| !part.is_empty()) {
        caps = caps.child(keycap(part, color, &look));
    }
    let panel = row()
        .key("shortcut-card")
        .w(panel_width)
        .h(HEIGHT)
        .center()
        .radius(14.0)
        .fill(look.panel)
        .border(1.0, look.edge)
        .shadow(6.0, 20.0, th.shadow)
        .child(caps)
        .absolute(0.0, if above { 0.0 } else { TAIL });

    let (triangle, sides) = if above {
        ("M0 0L8 8L16 0Z", "M0 0L8 8L16 0")
    } else {
        ("M0 8L8 0L16 8Z", "M0 8L8 0L16 8")
    };
    let shape = Shape::new()
        .fill_svg(triangle, look.panel)
        .stroke_svg(sides, 1.0, LineCap::Butt, look.edge)
        .view_box(16.0, 8.0);
    // Over the panel's edge, so the two read as one outline.
    let tail = canvas(shape)
        .size(16.0, 8.0)
        .inert()
        .key("shortcut-tail")
        .absolute(
            (centre - left - 8.0).clamp(12.0, (panel_width - 28.0).max(12.0)),
            if above { HEIGHT - 1.0 } else { 1.0 },
        );

    Some(
        el().key("shortcut-popover")
            .role("dialog")
            .label(format!("{} · {}", t("Set Shortcut"), capture.title))
            .absolute(left + shift, top)
            .size(panel_width, HEIGHT + TAIL)
            .child(panel)
            .child(tail)
            .modal(true, |s: &mut State| s.end_capture()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_shakes_both_ways_and_settles() {
        let offsets: Vec<f32> = (0..30).map(|frame| shake(frame as f64 / 60.0)).collect();
        assert!(offsets.iter().any(|&x| x > 3.0) && offsets.iter().any(|&x| x < -3.0));
        assert!(offsets.iter().all(|x| x.abs() <= SHAKE_POINTS as f32));
        assert_eq!(shake(SHAKE_SECONDS), 0.0);
    }
}
