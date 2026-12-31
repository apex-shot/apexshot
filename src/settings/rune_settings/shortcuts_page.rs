//! Recording a shortcut: a popover by the row that shows the keys as they are
//! pressed, shakes when a combination is already taken and saves one that is
//! free. What the keys are called and which of them count is decided by the
//! GTK page's code.

use std::f32::consts::PI;
use std::f64::consts::TAU;

use rune::{
    canvas, col, el, row, Color, Cx, Direction, El, Key, KeyEvent, LineCap, Mods, Shape, Tx,
};

use super::controls::{ink, styled};
use super::pages::{self, Control, SetShortcut};
use super::{Message, Page, State};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::hotkeys::conflicts::{apexshot_owner, Combo};
use crate::i18n::{empty_shortcut_label, t, tfmt};
use crate::settings::shortcuts::{handle_shortcut_key, ShortcutKeyOutcome};

const WIDTH: f32 = 300.0;
const HEIGHT: f32 = 122.0;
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
    /// Saved, or removed when empty. The popover leaves at `until`.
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
    pages::sections(Page::Shortcuts, config, s.desktop)
        .into_iter()
        .flat_map(|section| section.rows)
        .filter_map(|row| match row.control {
            Control::Shortcut { value, .. } => Some((row.id, row.title, value)),
            _ => None,
        })
        .collect()
}

impl State {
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
            ShortcutKeyOutcome::Disable => self.save_shortcut(String::new(), tx),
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

/// A key as it sits on a keyboard: a face over its lower edge.
fn keycap(name: &str, color: Color, th: &Theme) -> El {
    let light = th.bg == Color::srgb(0xFFFFFF);
    let (top, bottom, lip, edge) = if light {
        (0xFFFFFF, 0xF0F1F3, 0xC4C6CC, Color::BLACK.alpha(0.10))
    } else {
        (0x35353A, 0x27272B, 0x0B0B0D, Color::WHITE.alpha(0.09))
    };
    let mut face = el()
        .h(40.0)
        .px(10.0)
        .radius(8.0)
        .linear_gradient(PI, [(0.0, Color::srgb(top)), (1.0, Color::srgb(bottom))])
        .border(1.0, edge);
    // Modifiers are wide with their name in the corner, as on a keyboard.
    face = if matches!(name, "Ctrl" | "Alt" | "Shift" | "Super") {
        face.min_w(60.0)
            .pb(5.0)
            .items_end()
            .justify_end()
            .child(styled(name, 11.5, 600.0, color))
    } else {
        face.min_w(40.0)
            .center()
            .child(styled(name, 16.0, 600.0, color))
    };
    col().pb(3.0).radius(9.0).fill(Color::srgb(lip)).child(face)
}

fn keycaps(shortcut: &str, color: Color, th: &Theme) -> El {
    let mut caps = row().gap(6.0).items_center().dir(Direction::Ltr);
    for part in shortcut.split('+').filter(|part| !part.is_empty()) {
        caps = caps.child(keycap(part, color, th));
    }
    caps
}

/// What the popover shows: the keys and the line under them.
fn face(capture: &Capture, th: &Theme) -> (El, El) {
    let hint = |words: String, color: Color| {
        styled(words, 12.0, 500.0, color)
            .wrap()
            .w_full()
            .align(rune::Align::Center)
            .key("shortcut-status")
    };
    let how = || {
        hint(
            t("Press Esc to cancel or Backspace to disable the keyboard shortcut"),
            th.text_muted,
        )
    };
    let nothing = || styled(empty_shortcut_label(), 14.0, 600.0, th.text_muted);
    match &capture.state {
        Recording::Waiting => {
            let held = held_names(capture.held);
            let caps = if !held.is_empty() {
                keycaps(&held, th.text, th)
            } else if capture.current.is_empty() {
                nothing()
            } else {
                // What it is now, waiting to be replaced.
                keycaps(&capture.current, th.text, th).opacity(0.4)
            };
            (caps, how())
        }
        Recording::Refused { keys, why, .. } => {
            (keycaps(keys, th.danger, th), hint(why.clone(), th.danger))
        }
        Recording::Saved { keys, .. } => {
            let green = Color::srgb(if th.bg == Color::srgb(0xFFFFFF) {
                0x12853F
            } else {
                0x2CC56C
            });
            let caps = if keys.is_empty() {
                nothing()
            } else {
                keycaps(keys, green, th)
            };
            (caps, hint(t("Saved"), green))
        }
    }
}

/// The popover by the row being recorded, pointing at its keys.
pub(super) fn popover(s: &State, th: &Theme, cx: &mut Cx<State>) -> Option<El> {
    let capture = s.capture.as_ref()?;
    let (window_width, window_height) = cx.window_size();
    let [x, y, width, height] = rune::memo::layout_with(capture.row, |rect| rect).unwrap_or([
        window_width / 2.0,
        window_height / 2.0,
        0.0,
        0.0,
    ]);
    let centre = x + width / 2.0;
    let left = (centre - WIDTH / 2.0)
        .min(window_width - WIDTH - MARGIN)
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

    let (caps, status) = face(capture, th);
    let panel = col()
        .key("shortcut-card")
        .w(WIDTH)
        .h(HEIGHT)
        .px(16.0)
        .gap(10.0)
        .items_center()
        .justify_center()
        .radius(14.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(8.0, 28.0, th.shadow)
        .child(
            row()
                .key("shortcut-keys")
                .h(46.0)
                .items_center()
                .justify_center()
                .child(caps),
        )
        .child(status)
        .absolute(0.0, if above { 0.0 } else { TAIL });

    let (triangle, sides) = if above {
        ("M0 0L8 8L16 0Z", "M0 0L8 8L16 0")
    } else {
        ("M0 8L8 0L16 8Z", "M0 8L8 0L16 8")
    };
    let shape = Shape::new()
        .fill_svg(triangle, th.panel)
        .stroke_svg(sides, 1.0, LineCap::Butt, th.border_strong)
        .view_box(16.0, 8.0);
    // Over the panel's edge, so the two read as one outline.
    let tail = canvas(shape)
        .size(16.0, 8.0)
        .inert()
        .key("shortcut-tail")
        .absolute(
            (centre - left - 8.0).clamp(14.0, WIDTH - 30.0),
            if above { HEIGHT - 1.0 } else { 1.0 },
        );

    Some(
        el().key("shortcut-popover")
            .role("dialog")
            .label(format!("{} · {}", t("Set Shortcut"), capture.title))
            .absolute(left + shift, top)
            .size(WIDTH, HEIGHT + TAIL)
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
