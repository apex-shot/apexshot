//! The settings window's controls, in the editors' Rune look. None carries a
//! handler; the caller adds one.

use rune::{col, el, row, text, Color, Cursor, El, TextStyle};

use super::icons::{glyph, Glyph};
use crate::capture::editor::rune_image_editor::theme::Theme;

pub(super) const RADIUS: f32 = 6.0;
const HEIGHT: f32 = 30.0;

pub(super) fn styled(content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(content.into())
        .font(TextStyle::new(size, weight))
        .color(color)
}

/// The colour fills and hairlines are washes of, light on dark and back.
pub(super) fn ink(t: &Theme) -> Color {
    if t.bg == Color::srgb(0xFFFFFF) {
        t.text
    } else {
        Color::WHITE
    }
}

pub(super) fn field_fill(t: &Theme) -> Color {
    ink(t).alpha(0.065)
}

pub(super) fn hairline(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.border)
}

/// A pressable element named `name` to assistive technology.
fn pressable(key: impl Into<String>, role: &'static str, name: &str, enabled: bool) -> El {
    let element = el()
        .key(key.into())
        .role(role)
        .label(name.to_string())
        .disabled(!enabled)
        .focusable(enabled);
    if enabled {
        element.cursor(Cursor::Pointer)
    } else {
        element.opacity(0.4)
    }
}

pub(super) fn toggle(key: impl Into<String>, name: &str, on: bool, enabled: bool, t: &Theme) -> El {
    pressable(key, "switch", name, enabled)
        .checked(on)
        .size(36.0, 20.0)
        .radius(10.0)
        .fill(if on { t.accent } else { ink(t).alpha(0.16) })
        .child(
            el().size(16.0, 16.0)
                .radius(8.0)
                .fill(Color::WHITE)
                .shadow(1.0, 3.0, Color::BLACK.alpha(0.3))
                .pin(Some(if on { 18.0 } else { 2.0 }), Some(2.0), None, None),
        )
}

fn tick_box(on: bool, t: &Theme) -> El {
    let square = el().size(18.0, 18.0).radius(5.0).center();
    if on {
        square
            .fill(t.accent)
            .child(glyph(Glyph::Check, 13.0, t.accent_text))
    } else {
        square.border(1.5, ink(t).alpha(0.24))
    }
}

pub(super) fn checkbox(
    key: impl Into<String>,
    name: &str,
    on: bool,
    enabled: bool,
    t: &Theme,
) -> El {
    pressable(key, "checkbox", name, enabled)
        .checked(on)
        .radius(RADIUS)
        .child(
            row()
                .items_center()
                .gap(8.0)
                .child(tick_box(on, t))
                .child(styled(name, 12.5, 500.0, t.text)),
        )
}

/// One of a short list, with its own explanation and a tick box at the
/// trailing edge. Picking one clears the others.
pub(super) fn radio(
    key: impl Into<String>,
    name: &str,
    hint: Option<&str>,
    on: bool,
    t: &Theme,
) -> El {
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(styled(name, 12.5, 500.0, t.text));
    if let Some(hint) = hint {
        words = words.child(styled(hint, 12.0, 400.0, t.text_secondary).wrap());
    }
    pressable(key, "radio", name, true)
        .checked(on)
        .w_full()
        .radius(RADIUS)
        .hover(ink(t).alpha(0.03))
        .child(
            row()
                .w_full()
                .py(7.0)
                .gap(12.0)
                .items_center()
                .child(words)
                .child(tick_box(on, t)),
        )
}

pub(super) fn segment_tray(t: &Theme) -> El {
    row()
        .padding(2.0)
        .gap(2.0)
        .radius(RADIUS + 2.0)
        .fill(field_fill(t))
}

pub(super) fn segment(
    key: impl Into<String>,
    name: &str,
    active: bool,
    enabled: bool,
    t: &Theme,
) -> El {
    let fill = if active {
        ink(t).alpha(0.11)
    } else {
        Color::TRANSPARENT
    };
    pressable(key, "radio", name, enabled)
        .checked(active)
        .h(HEIGHT - 4.0)
        .px(12.0)
        .radius(RADIUS)
        .fill(fill)
        .hover(if active { fill } else { ink(t).alpha(0.05) })
        .center()
        .child(styled(
            name,
            12.0,
            500.0,
            if active { t.text } else { t.text_secondary },
        ))
}

/// The closed face of a dropdown.
pub(super) fn select(
    key: impl Into<String>,
    name: &str,
    value: &str,
    open: bool,
    enabled: bool,
    t: &Theme,
) -> El {
    pressable(key, "combobox", name, enabled)
        .expanded(open)
        .h(HEIGHT)
        .min_w(168.0)
        .radius(RADIUS)
        .fill(field_fill(t))
        .hover(ink(t).alpha(0.05))
        .child(
            row()
                .w_full()
                .h_full()
                .px(10.0)
                .gap(8.0)
                .items_center()
                .justify_between()
                .child(styled(value, 12.5, 500.0, t.text))
                .child(glyph(Glyph::ChevronDown, 15.0, t.text_secondary)),
        )
}

pub(super) fn button(
    key: impl Into<String>,
    name: &str,
    primary: bool,
    enabled: bool,
    t: &Theme,
) -> El {
    let (fill, hover, color) = if primary {
        (t.accent, t.accent_hover, t.accent_text)
    } else {
        (ink(t).alpha(0.09), ink(t).alpha(0.13), t.text)
    };
    pressable(key, "button", name, enabled)
        .h(HEIGHT)
        .px(14.0)
        .radius(RADIUS)
        .fill(fill)
        .hover_fill(hover)
        .press(ink(t).alpha(0.08))
        .center()
        .child(styled(name, 12.5, 600.0, color))
}

/// A square button showing an icon.
pub(super) fn icon_button(
    key: impl Into<String>,
    name: &str,
    kind: Glyph,
    enabled: bool,
    t: &Theme,
) -> El {
    pressable(key, "button", name, enabled)
        .help(name.to_string())
        .size(28.0, 28.0)
        .radius(RADIUS)
        .hover(t.hover)
        .press(t.press)
        .center()
        .child(glyph(kind, 16.0, t.text_secondary))
}

/// The track of a slider: the filled part, a handle at its end and the value.
pub(super) fn slider_face(fraction: f32, value: &str, t: &Theme) -> El {
    let mut track = el()
        .size(220.0, HEIGHT)
        .radius(8.0)
        .fill(field_fill(t))
        .inert();
    if fraction > 0.0 {
        track = track.child(
            el().absolute(0.0, 0.0)
                .w_frac(fraction)
                .h_full()
                .radius(8.0)
                .fill(ink(t).alpha(0.10)),
        );
    }
    track
        .child(
            row().absolute(0.0, 0.0).w_full().h_full().child(
                row()
                    .w_frac(fraction.clamp(0.035, 0.965))
                    .h_full()
                    .items_center()
                    .justify_end()
                    .child(el().size(2.0, 14.0).radius(1.0).fill(ink(t).alpha(0.82))),
            ),
        )
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .px(12.0)
                .items_center()
                .justify_end()
                .child(styled(value, 12.0, 500.0, t.text)),
        )
}

/// A small window drawn with the colours of `theme`, for the appearance
/// choices.
fn miniature(light: bool) -> El {
    let (window, side, line, block) = if light {
        (0xF7F7F8, 0xEDEEF0, 0xDCDDE1, 0xE6E7EA)
    } else {
        (0x141416, 0x1B1B1E, 0x34343A, 0x26262B)
    };
    let bar = |width: f32| el().size(width, 6.0).radius(3.0).fill(Color::srgb(line));
    let dot = |color: u32| el().size(5.0, 5.0).radius(2.5).fill(Color::srgb(color));
    row()
        .w_full()
        .h_full()
        .fill(Color::srgb(window))
        .child(
            col()
                .w(44.0)
                .h_full()
                .px(6.0)
                .pt(7.0)
                .gap(6.0)
                .fill(Color::srgb(side))
                .child(
                    row()
                        .gap(3.0)
                        .mb(3.0)
                        .child(dot(0xFF5F57))
                        .child(dot(0xFEBC2E))
                        .child(dot(0x28C840)),
                )
                .child(bar(30.0))
                .child(bar(24.0))
                .child(bar(28.0)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .padding(9.0)
                .gap(7.0)
                .child(bar(46.0))
                .child(el().w_full().h(22.0).radius(4.0).fill(Color::srgb(block)))
                .child(el().w_full().h(22.0).radius(4.0).fill(Color::srgb(block))),
        )
}

/// A theme choice drawn as the window it produces; `system` shows both.
pub(super) fn theme_card(
    key: impl Into<String>,
    theme: &str,
    name: &str,
    on: bool,
    t: &Theme,
) -> El {
    let preview = match theme {
        "system" => row()
            .w_full()
            .h_full()
            .child(
                el().w_frac(0.5)
                    .h_full()
                    .clip_x()
                    .child(miniature(true).w(150.0)),
            )
            .child(
                el().w_frac(0.5)
                    .h_full()
                    .clip_x()
                    .child(miniature(false).w(150.0)),
            ),
        other => miniature(other == "light"),
    };
    let frame = el()
        .w_full()
        .h(92.0)
        .radius(9.0)
        .padding(3.0)
        .border(2.0, if on { t.accent } else { t.card_border })
        .child(el().w_full().h_full().clip_rounded(6.0).child(preview));
    pressable(key, "radio", name, true)
        .checked(on)
        .w(0.0)
        .grow(1.0)
        .radius(9.0)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(frame)
                .child(styled(
                    name,
                    12.0,
                    500.0,
                    if on { t.text } else { t.text_secondary },
                )),
        )
}
