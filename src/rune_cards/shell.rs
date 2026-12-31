//! Parts every style shares, in the look of the dialogs in Settings and
//! History: their type sizes and their buttons.

use rune::{col, el, row, text, Color, El, TextStyle};

use super::content::{Content, Extra, Tone};
pub(super) use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::rune_ui::{button, field_fill, styled, RADIUS};

pub(super) fn panel(th: &Theme, width: f32) -> El {
    col()
        .w(width)
        .radius(14.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
}

pub(super) fn tone(th: &Theme, tone: Tone) -> Color {
    match tone {
        Tone::Brand => th.accent,
        Tone::Good => Color::srgb(0x1FAF5A),
        Tone::Bad => th.danger,
    }
}

/// Text that wraps.
pub(super) fn para(
    content: impl Into<String>,
    size: f32,
    weight: f32,
    line: f32,
    color: Color,
) -> El {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line;
    text(content.into())
        .font(style)
        .color(color)
        .wrap()
        .w_full()
}

pub(super) fn action(th: &Theme, label: &str, primary: bool) -> El {
    button(format!("button-{label}"), label, primary, true, th)
}

/// How a code sits: large in the middle, large at the left, or small.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fit {
    Centred,
    Left,
    Compact,
}

/// The code or the progress bar some windows carry.
pub(super) fn extra(th: &Theme, content: &Content, fit: Fit) -> Option<El> {
    match content.extra {
        Extra::None => None,
        Extra::Code(code) => Some(code_cells(th, code, fit)),
        Extra::Progress(done) => Some(progress(th, done)),
    }
}

/// One cell per character, as the sign-in card in Settings draws the code.
fn code_cells(th: &Theme, code: &str, fit: Fit) -> El {
    let mut cells = row()
        .w_full()
        .gap(4.0)
        .pt(8.0)
        .items_center()
        .dir(rune::Direction::Ltr);
    if fit == Fit::Centred {
        cells = cells.justify_center();
    }
    let (width, height) = if fit == Fit::Compact {
        (24.0, 32.0)
    } else {
        (32.0, 42.0)
    };
    for character in code.chars() {
        cells = cells.child(match character {
            '-' => el()
                .w(10.0)
                .center()
                .child(styled("–", 16.0, 600.0, th.text_muted)),
            other => el()
                .size(width, height)
                .radius(RADIUS)
                .fill(field_fill(th))
                .center()
                .child(styled(other.to_string(), height * 0.46, 600.0, th.text)),
        });
    }
    cells
}

fn progress(th: &Theme, done: f32) -> El {
    col()
        .w_full()
        .pt(8.0)
        .gap(6.0)
        .child(
            el().w_full()
                .h(4.0)
                .radius(2.0)
                .fill(th.control_track)
                .child(
                    el().absolute(0.0, 0.0)
                        .w_frac(done)
                        .h_full()
                        .radius(2.0)
                        .fill(th.accent),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(styled("24 of 38 MB", 12.0, 400.0, th.text_muted))
                .child(styled("64%", 12.0, 600.0, th.text_secondary)),
        )
}
