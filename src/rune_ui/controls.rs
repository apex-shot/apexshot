//! The controls both windows use, in the editors' Rune look. None carries a
//! handler; the caller adds one.

use rune::{el, text, Color, Cursor, El, TextStyle};

use super::icons::{glyph, Glyph};
use crate::capture::editor::rune_image_editor::theme::Theme;

pub(crate) const RADIUS: f32 = 6.0;
pub(crate) const HEIGHT: f32 = 30.0;

pub(crate) fn styled(content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(content.into())
        .font(TextStyle::new(size, weight))
        .color(color)
}

/// The colour fills and hairlines are washes of, light on dark and back.
pub(crate) fn ink(t: &Theme) -> Color {
    if t.bg == Color::srgb(0xFFFFFF) {
        t.text
    } else {
        Color::WHITE
    }
}

pub(crate) fn field_fill(t: &Theme) -> Color {
    ink(t).alpha(0.065)
}

#[cfg_attr(not(feature = "rune-settings"), allow(dead_code))]
pub(crate) fn hairline(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.border)
}

/// A pressable element named `name` to assistive technology.
pub(crate) fn pressable(
    key: impl Into<String>,
    role: &'static str,
    name: &str,
    enabled: bool,
) -> El {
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

pub(crate) fn button(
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
pub(crate) fn icon_button(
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
