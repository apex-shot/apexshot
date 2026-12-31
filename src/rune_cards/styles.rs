//! Three ways of drawing the same window, and the display picker.

use std::f32::consts::PI;

use rune::{col, el, row, Align, Color, Cursor, El};

use super::content::Content;
use super::icon::icon;
use super::shell::{action, extra, panel, para, tone, Fit, Theme};
use crate::rune_ui::{field_fill, glyph, icon_button, styled, Glyph, RADIUS};

fn cross(th: &Theme) -> El {
    icon_button("window-close", "Close", Glyph::X, true, th).pin(None, Some(10.0), Some(10.0), None)
}

/// The buttons in a centred row, the main one first.
fn buttons(th: &Theme, content: &Content) -> El {
    let mut line = row().gap(8.0).items_center();
    if let Some(label) = &content.main {
        line = line.child(action(th, label, true));
    }
    for label in &content.others {
        line = line.child(action(th, label, false));
    }
    line
}

/// A: a 3D icon over centred words.
pub(super) fn with_icon(th: &Theme, content: &Content) -> El {
    let centred = |element: El| element.align(Align::Center);
    let mut card = panel(th, 380.0)
        .px(22.0)
        .pt(30.0)
        .pb(22.0)
        .gap(6.0)
        .items_center()
        .child(icon(content.icon, 96.0))
        .child(el().h(6.0))
        .child(centred(para(
            content.title.clone(),
            15.0,
            600.0,
            20.0,
            th.text,
        )))
        .child(centred(para(
            content.body.clone(),
            12.5,
            400.0,
            18.0,
            th.text_secondary,
        )));
    if let Some(extra) = extra(th, content, Fit::Centred) {
        card = card.child(extra);
    }
    for note in &content.notes {
        card = card.child(centred(para(
            note.clone(),
            12.0,
            400.0,
            17.0,
            th.text_muted,
        )));
    }
    if content.main.is_some() || !content.others.is_empty() {
        card = card.child(el().h(10.0)).child(buttons(th, content));
    }
    card.child(cross(th))
}

/// B: a colour fading into the card behind one white mark, words to the left
/// and a full-width button.
pub(super) fn with_stage(th: &Theme, content: &Content) -> El {
    let colour = tone(th, content.tone);
    let stage = el()
        .w_full()
        .h(188.0)
        .linear_gradient(
            PI,
            [
                (0.0, colour),
                (0.55, colour.alpha(0.5)),
                (1.0, colour.alpha(0.0)),
            ],
        )
        .center()
        .child(icon(content.glyph, 92.0));
    let close = el()
        .key("window-close")
        .role("button")
        .label("Close")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(Color::BLACK.alpha(0.26))
        .center()
        .pin(None, Some(12.0), Some(12.0), None)
        .child(glyph(Glyph::X, 14.0, Color::WHITE));

    let mut words = col()
        .w_full()
        .px(22.0)
        .pt(4.0)
        .pb(if content.others.is_empty() {
            22.0
        } else {
            14.0
        })
        .gap(6.0)
        .child(para(content.title.clone(), 17.0, 600.0, 23.0, th.text))
        .child(para(
            content.body.clone(),
            12.5,
            400.0,
            19.0,
            th.text_secondary,
        ));
    if let Some(extra) = extra(th, content, Fit::Left) {
        words = words.child(extra);
    }
    for note in &content.notes {
        words = words.child(para(note.clone(), 12.0, 400.0, 17.0, th.text_muted));
    }
    if let Some(label) = &content.main {
        words = words
            .child(el().h(8.0))
            .child(action(th, label, true).w_full().h(38.0).radius(10.0));
    }
    if !content.others.is_empty() {
        let mut others = row().w_full().gap(4.0).justify_center();
        for label in &content.others {
            others = others.child(
                action(th, label, false)
                    .fill(Color::TRANSPARENT)
                    .hover_fill(th.hover),
            );
        }
        words = words.child(others);
    }
    panel(th, 360.0)
        .clip_rounded(14.0)
        .child(stage)
        .child(words)
        .child(close)
}

/// C: a compact card with a keycap leaning in from the left.
pub(super) fn with_keycap(th: &Theme, content: &Content) -> El {
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .py(18.0)
        .pr(36.0)
        .gap(4.0)
        .child(para(content.title.clone(), 14.0, 600.0, 19.0, th.text))
        .child(para(
            content.body.clone(),
            12.5,
            400.0,
            18.0,
            th.text_secondary,
        ));
    if let Some(extra) = extra(th, content, Fit::Compact) {
        words = words.child(extra);
    }
    for note in &content.notes {
        words = words.child(para(note.clone(), 11.5, 400.0, 16.0, th.text_muted));
    }
    if content.main.is_some() || !content.others.is_empty() {
        words = words.child(el().h(6.0)).child(buttons(th, content));
    }
    panel(th, 520.0)
        .clip_rounded(14.0)
        .child(
            row()
                .w_full()
                .min_h(132.0)
                .gap(14.0)
                .items_center()
                .child(
                    el().w(140.0)
                        .h(124.0)
                        .child(icon(content.key, 160.0).absolute(-14.0, -14.0)),
                )
                .child(words),
        )
        .child(cross(th))
}

/// A display as a rectangle of its own shape, with its number on it.
fn display(th: &Theme, number: usize, name: &str, size: (u32, u32), chosen: bool) -> El {
    let (width, height) = (size.0 as f32 * 0.078, size.1 as f32 * 0.078);
    let (fill, edge) = if chosen {
        (th.accent.alpha(0.12), th.accent)
    } else {
        (field_fill(th), th.border_strong)
    };
    col()
        .key(format!("display-{number}"))
        .role("button")
        .label(name.to_string())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .gap(3.0)
        .items_center()
        .child(
            el().size(width, height)
                .radius(RADIUS)
                .fill(fill)
                .border(if chosen { 1.5 } else { 1.0 }, edge)
                .center()
                .child(styled(number.to_string(), 24.0, 600.0, th.text)),
        )
        .child(el().h(5.0))
        .child(styled(name, 12.5, 600.0, th.text))
        .child(styled(
            format!("{} × {}", size.0, size.1),
            12.0,
            400.0,
            th.text_muted,
        ))
}

pub(super) fn monitor_picker(th: &Theme) -> El {
    panel(th, 460.0)
        .child(
            col()
                .w_full()
                .px(22.0)
                .pt(20.0)
                .gap(4.0)
                .child(styled("Choose a display", 15.0, 600.0, th.text))
                .child(styled(
                    "Pick the screen to capture.",
                    12.5,
                    400.0,
                    th.text_secondary,
                )),
        )
        .child(
            row()
                .w_full()
                .px(22.0)
                .pt(20.0)
                .pb(22.0)
                .gap(14.0)
                .justify_center()
                .items_end()
                .child(display(th, 1, "eDP-1", (1920, 1200), false))
                .child(display(th, 2, "DP-2", (2560, 1440), true)),
        )
        .child(cross(th))
}
