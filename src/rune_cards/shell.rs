//! The card every one of these windows is: an icon, a headline, a line of
//! text and one clear action.

use rune::{col, el, text, Align, Color, Cursor, El, TextStyle};

use super::icon::{icon, Icon};
use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::rune_ui::{glyph, styled, Glyph};

pub(super) const WIDTH: f32 = 360.0;
pub(super) const INSET: f32 = 32.0;

/// The colours of one theme.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub th: Theme,
    pub dark: bool,
    pub surface: Color,
    pub edge: Color,
}

impl Look {
    pub(super) fn new(dark: bool) -> Self {
        let (surface, edge) = if dark {
            (Color::srgb(0x1A1A1D), Color::WHITE.alpha(0.09))
        } else {
            (Color::WHITE, Color::BLACK.alpha(0.06))
        };
        Self {
            th: theme(dark),
            dark,
            surface,
            edge,
        }
    }
}

pub(super) fn card(look: &Look, width: f32) -> El {
    col()
        .w(width)
        .radius(30.0)
        .fill(look.surface)
        .border(1.0, look.edge)
        .shadow(
            14.0,
            36.0,
            Color::BLACK.alpha(if look.dark { 0.45 } else { 0.12 }),
        )
}

/// The plain cross in the corner.
pub(super) fn close(look: &Look) -> El {
    el().key("close")
        .role("button")
        .label("Close")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(30.0, 30.0)
        .radius(15.0)
        .hover(look.th.hover)
        .center()
        .pin(None, Some(16.0), Some(16.0), None)
        .child(glyph(Glyph::X, 17.0, look.th.text_muted))
}

/// Text that wraps, centred.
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
        .align(Align::Center)
        .w_full()
}

/// The icon, headline and line of text that open every card.
pub(super) fn head(
    look: &Look,
    kind: Icon,
    title: impl Into<String>,
    words: impl Into<String>,
) -> El {
    col()
        .w_full()
        .px(INSET)
        .pt(34.0)
        .items_center()
        .child(icon(kind, 124.0))
        .child(el().h(14.0))
        .child(para(title, 20.0, 600.0, 26.0, look.th.text))
        .child(el().h(8.0))
        .child(para(words, 13.5, 400.0, 20.0, look.th.text_secondary))
}

/// The one action that matters: a flat pill, white on dark, black on light.
pub(super) fn primary(look: &Look, label: &str) -> El {
    let (fill, hover, ink) = if look.dark {
        (0xF4F4F5, 0xFFFFFF, 0x161619)
    } else {
        (0x161619, 0x2A2A30, 0xFFFFFF)
    };
    button(label)
        .w_full()
        .h(46.0)
        .radius(23.0)
        .fill(Color::srgb(fill))
        .hover_fill(Color::srgb(hover))
        .child(styled(label, 14.0, 600.0, Color::srgb(ink)))
}

/// Every other action: words only.
pub(super) fn quiet(look: &Look, label: &str) -> El {
    button(label)
        .h(32.0)
        .px(12.0)
        .radius(16.0)
        .hover(look.th.hover)
        .child(styled(label, 13.0, 500.0, look.th.text_muted))
}

fn button(label: &str) -> El {
    el().key(format!("button-{label}"))
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .center()
}

/// The main action over the smaller ones, closing the card.
pub(super) fn actions(main: Option<El>, others: Vec<El>) -> El {
    let mut line = rune::row().gap(6.0).items_center().justify_center();
    for other in others {
        line = line.child(other);
    }
    let mut foot = col()
        .w_full()
        .px(INSET)
        .pt(24.0)
        .pb(20.0)
        .gap(8.0)
        .items_center();
    if let Some(main) = main {
        foot = foot.child(main);
    }
    foot.child(line)
}
