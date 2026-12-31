//! The parts of a window both share: the sidebar's rows and the notice card.

use rune::{col, el, row, Color, Cursor, El, Transition};

use super::controls::{ink, styled};
use super::icons::{glyph, Glyph};
use crate::capture::editor::rune_image_editor::theme::Theme;

/// A sidebar row: the chosen one is grey with an orange icon.
pub(crate) fn nav_row(
    key: impl Into<String>,
    mark: Glyph,
    name: String,
    active: bool,
    trailing: Option<String>,
    th: &Theme,
) -> El {
    let (icon, label, fill) = if active {
        (th.accent, th.text, ink(th).alpha(0.10))
    } else {
        (th.text_secondary, th.text_secondary, Color::TRANSPARENT)
    };
    let mut line = row()
        .w_full()
        .h_full()
        .px(10.0)
        .gap(10.0)
        .items_center()
        .child(glyph(mark, 16.0, icon))
        .child(styled(name.clone(), 12.5, 500.0, label).grow(1.0));
    if let Some(trailing) = trailing {
        line = line.child(styled(trailing, 11.5, 500.0, th.text_muted));
    }
    el().key(key.into())
        .role("button")
        .label(name)
        .checked(active)
        .focusable(true)
        .w_full()
        .h(32.0)
        .radius(7.0)
        .fill(fill)
        .hover_fill(if active { fill } else { th.hover })
        .cursor(Cursor::Pointer)
        .child(line)
}

/// The card in a corner that says what happened.
pub(crate) fn notice_card(
    key: &'static str,
    failed: bool,
    title: &str,
    detail: Option<&str>,
    th: &Theme,
) -> El {
    // A passing message stays quiet; only a failure takes a colour.
    let mark = if failed {
        glyph(Glyph::TriangleAlert, 16.0, th.danger)
    } else {
        glyph(Glyph::Check, 16.0, th.text_secondary)
    };
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(styled(title, 13.0, 600.0, th.text).wrap_anywhere());
    if let Some(detail) = detail {
        words = words.child(styled(detail, 12.0, 400.0, th.text_secondary).wrap_anywhere());
    }
    row()
        .key(key)
        .role("status")
        // A failure's text is long: give it the room from the start.
        .min_w(if failed { 420.0 } else { 240.0 })
        .max_w(420.0)
        .px(14.0)
        .py(11.0)
        .gap(11.0)
        .items_center()
        .radius(11.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(10.0, 32.0, th.shadow)
        .transition(Transition::offset(0.0, 12.0).combined(Transition::opacity()))
        .child(mark)
        .child(words)
}
