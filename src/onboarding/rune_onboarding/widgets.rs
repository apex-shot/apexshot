//! Buttons, headings and rows shared by the onboarding steps.

use rune::{col, el, row, text, Align, Color, El, LoopSpec, Span, TextShadow, TextStyle};
use unicode_segmentation::UnicodeSegmentation;

use super::art;
use super::theme::{Theme, Tones};
use crate::onboarding::blur_text::character_progress;
use crate::onboarding::motion::ease_out_cubic;

pub(super) fn font(size: f32, weight: f32, line: f32) -> TextStyle {
    TextStyle::new(size, weight).lh(line)
}

fn headline_font() -> TextStyle {
    font(28.0, 600.0, 39.0).tracking(-0.6)
}

fn copy_font() -> TextStyle {
    font(15.0, 400.0, 24.0)
}

/// A labelled button. The caller sizes it and adds the press handler.
fn button(key: &'static str, label: String, tones: Tones, style: TextStyle) -> El {
    let button = el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .hover_group()
        .radius(6.0)
        .center()
        .hover_fill(tones.hover)
        .press_fill(tones.press)
        .child(
            text(label)
                .font(style)
                .color(tones.ink)
                .group_color(tones.hover_ink),
        );
    match tones.fill {
        Some(fill) => button.fill(fill),
        None => button,
    }
}

/// The orange action that fills the column.
pub(super) fn primary(key: &'static str, label: String, enabled: bool, t: &Theme) -> El {
    let style = font(14.0, 600.0, 18.0);
    let control = if enabled {
        button(key, label, t.primary, style)
    } else {
        el().key(key)
            .role("button")
            .label(label.clone())
            .disabled(true)
            .center()
            .fill(t.primary_disabled)
            .child(text(label).font(style).color(t.primary_disabled_ink))
    };
    control.w_full().h(42.0).radius(7.0)
}

/// A text-only button, for the choices beside the primary action.
pub(super) fn quiet(key: &'static str, label: String, t: &Theme) -> El {
    button(key, label, t.quiet, font(13.0, 500.0, 16.0))
        .h(34.0)
        .px(10.0)
}

pub(super) fn secondary(key: &'static str, label: String, enabled: bool, t: &Theme) -> El {
    let control = button(key, label, t.secondary, font(13.0, 400.0, 16.0))
        .h(32.0)
        .px(12.0);
    if enabled {
        control
    } else {
        control.disabled(true).opacity(0.5)
    }
}

pub(super) fn danger(key: &'static str, label: String, t: &Theme) -> El {
    button(key, label, t.danger, font(13.0, 400.0, 16.0))
        .h(36.0)
        .px(14.0)
}

fn headline(title: String, width: f32, t: &Theme) -> El {
    text(title)
        .font(headline_font())
        .color(t.text)
        .align(Align::Center)
        .wrap()
        .max_w(width)
}

/// Title over supporting copy, centred. The widths reproduce where the GTK
/// window wraps each step's text.
pub(super) fn heading(title: String, copy: String, width: f32, copy_width: f32, t: &Theme) -> El {
    col()
        .key("heading")
        .items_center()
        .gap(8.0)
        .child(headline(title, width, t))
        .child(
            text(copy)
                .font(copy_font())
                .color(t.muted)
                .align(Align::Center)
                .wrap()
                .max_w(copy_width),
        )
}

/// The Welcome heading, sharpening `elapsed` milliseconds after the page shows.
pub(super) fn revealed_heading(
    title: String,
    copy: String,
    width: f32,
    copy_width: f32,
    elapsed: f64,
    t: &Theme,
) -> El {
    col()
        .key("heading")
        .items_center()
        .gap(8.0)
        .child(
            sharpening_text(title, headline_font(), t.text, elapsed, 360.0, 1000.0)
                .key("headline")
                .align(Align::Center)
                .wrap()
                .max_w(width),
        )
        .child(
            sharpening_text(copy, copy_font(), t.muted, elapsed, 850.0, 850.0)
                .key("copy")
                .align(Align::Center)
                .wrap()
                .max_w(copy_width),
        )
}

/// `content` coming into focus character by character. Spans recolour the
/// shaped text and a blurred shadow stands in for each unfocused character, so
/// wrapping and kerning are those of the finished line throughout.
fn sharpening_text(
    content: String,
    style: TextStyle,
    ink: Color,
    elapsed: f64,
    delay: f64,
    duration: f64,
) -> El {
    if elapsed >= delay + duration {
        return text(content).font(style).color(ink);
    }
    let characters: Vec<(usize, usize)> = content
        .grapheme_indices(true)
        .filter(|(_, grapheme)| !grapheme.trim().is_empty())
        .map(|(start, grapheme)| (start, start + grapheme.len()))
        .collect();
    let line = style.line_px();
    let mut spans = Vec::with_capacity(characters.len());
    let mut shadows = Vec::new();
    for (index, &(start, end)) in characters.iter().enumerate() {
        let progress = character_progress(elapsed, delay, duration, index, characters.len());
        let remaining = 1.0 - ease_out_cubic(progress) as f32;
        let progress = progress as f32;
        let visible = progress * progress * (3.0 - 2.0 * progress);
        spans.push(Span::new(start, end).color(ink.alpha(visible * (1.0 - remaining))));
        if visible * remaining > 0.0 {
            shadows.push((
                start..end,
                TextShadow::new(
                    0.0,
                    line * 0.12 * remaining,
                    line * 0.24 * remaining,
                    ink.alpha(visible * remaining),
                ),
            ));
        }
    }
    text(content)
        .font(style)
        .color(ink.alpha(0.0))
        .spans(spans)
        .text_shadow_ranges(shadows)
}

/// An icon beside a title and its explanation. `wrap_at` caps the explanation
/// where the GTK window wraps it.
pub(super) fn feature_row(
    art: El,
    title: String,
    subtitle: String,
    wrap_at: Option<f32>,
    t: &Theme,
) -> El {
    let subtitle = text(subtitle)
        .font(font(13.0, 400.0, 20.0))
        .color(t.muted)
        .wrap();
    row()
        .w_full()
        .items_center()
        .gap(12.0)
        .py(9.0)
        .child(el().size(28.0, 28.0).center().child(art))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .items_start()
                .gap(2.0)
                .child(
                    text(title)
                        .font(font(15.0, 500.0, 20.0))
                        .color(t.text)
                        .wrap(),
                )
                .child(match wrap_at {
                    Some(width) => subtitle.max_w(width),
                    None => subtitle,
                }),
        )
}

/// An action and its binding drawn as keycaps.
pub(super) fn shortcut_row(action: String, shortcut: &str, t: &Theme) -> El {
    let style = font(13.0, 500.0, 16.0);
    let mut keys = row().items_center().gap(4.0);
    let parts = shortcut
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let mut any = false;
    for part in parts {
        if any {
            keys = keys.child(text("+").font(style).color(t.plus).mx(2.0));
        }
        any = true;
        keys = keys.child(
            el().px(7.0)
                .h(24.0)
                .radius(5.0)
                .fill(t.keycap)
                .center()
                .child(text(part.to_string()).font(style).color(t.text)),
        );
    }
    if !any {
        keys = keys.child(text("—").font(style).color(t.muted));
    }
    row()
        .w_full()
        .items_center()
        .gap(16.0)
        .py(9.0)
        .child(text(action).font(font(14.0, 500.0, 20.0)).color(t.text))
        .child(el().grow(1.0))
        .child(keys)
}

pub(super) fn spinner(t: &Theme) -> El {
    el().size(16.0, 16.0)
        .child(art::spinner_track(t.ring_done))
        .child(
            art::spinner_arc(t.muted)
                .pin(Some(0.0), Some(0.0), None, None)
                .looping(LoopSpec::rotation(1.0)),
        )
}
