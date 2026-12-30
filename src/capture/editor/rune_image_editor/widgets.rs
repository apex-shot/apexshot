//! Small shared Rune controls used by the editor chrome.

use rune::{el, row, text, Color, Cursor, El, Phase, ScrollSpec, TextStyle, Tx};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::RuneImageEditorState;
use crate::capture::editor::types::DrawColor;

pub(super) fn draw_color(color: DrawColor) -> Color {
    Color::srgba_u8(
        (color.r.clamp(0.0, 1.0) * 255.0) as u8,
        (color.g.clamp(0.0, 1.0) * 255.0) as u8,
        (color.b.clamp(0.0, 1.0) * 255.0) as u8,
        (color.a.clamp(0.0, 1.0) * 255.0) as u8,
    )
}

pub(super) fn label(s: &str, size: f32, weight: f32, color: Color) -> El {
    text(s.to_string())
        .font(TextStyle::new(size, weight))
        .color(color)
}

pub(super) fn icon_button(
    key: &'static str,
    kind: Icon,
    label: &'static str,
    active: bool,
    t: &Theme,
) -> El {
    let fill = if active {
        t.selected
    } else {
        Color::TRANSPARENT
    };
    let hover = if active { t.selected_hover } else { t.hover };
    let color = if active { t.text } else { t.text_secondary };
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(6.0)
        .fill(fill)
        .hover(hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(icons::icon(kind, 18.0, color))
}

pub(super) fn plain_icon_button(
    key: &'static str,
    kind: Icon,
    label: &'static str,
    t: &Theme,
) -> El {
    icon_button(key, kind, label, false, t)
}

pub(super) fn toggle_button(key: &'static str, label_text: &str, on: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .label(label_text.to_string())
        .checked(on)
        .focusable(true)
        .w_full()
        .h(30.0)
        .px(10.0)
        .radius(6.0)
        .fill(if on { t.selected } else { t.hover })
        .hover(if on { t.selected_hover } else { t.press })
        .press(t.press)
        .items_center()
        .justify_between()
        .cursor(Cursor::Pointer)
        .child(label(label_text, 12.0, 500.0, t.text))
        .child(
            el().size(16.0, 16.0)
                .radius(4.0)
                .fill(if on { t.accent } else { t.control_track })
                .center()
                .child(if on {
                    icons::icon(Icon::Check, 12.0, t.accent_text)
                } else {
                    el()
                }),
        )
}

pub(super) fn text_button(
    key: impl Into<String>,
    label_text: impl Into<String>,
    t: &Theme,
    primary: bool,
) -> El {
    let key = key.into();
    let label_text = label_text.into();
    let (fill, hover, color) = if primary {
        (t.accent, t.accent_hover, t.accent_text)
    } else {
        (t.hover, t.press, t.text)
    };
    el().key(key)
        .role("button")
        .label(label_text.clone())
        .focusable(true)
        .h(28.0)
        .px(12.0)
        .radius(6.0)
        .fill(fill)
        .hover(hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(label(&label_text, 13.0, 500.0, color))
}

pub(super) fn card(t: &Theme) -> El {
    el().radius(9.0).fill(t.panel)
}

pub(super) fn card_row(t: &Theme) -> El {
    row().radius(9.0).fill(t.panel)
}

pub(super) fn divider(t: &Theme) -> El {
    el().w(1.0).h(22.0).mx(6.0).fill(t.border)
}

pub(super) fn vdivider(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.border)
}

pub(super) fn sidebar(t: &Theme) -> El {
    rune::col()
        .h_full()
        .w(super::theme::SIDEBAR_WIDTH)
        .min_h(0.0)
        .fill(t.sidebar)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.border)
}

pub(super) fn section_heading(s: &str, t: &Theme) -> El {
    label(s, 13.0, 600.0, t.text)
}

pub(super) fn slider_row(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    value_text: String,
    t: &Theme,
    apply: fn(&mut RuneImageEditorState, f32),
) -> El {
    slider_row_enabled(key, title, value, min, max, value_text, t, apply, true)
}

pub(super) fn slider_row_enabled(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    value_text: String,
    t: &Theme,
    apply: fn(&mut RuneImageEditorState, f32),
    enabled: bool,
) -> El {
    slider_body(
        key, title, value, min, max, value_text, t, apply, enabled, false,
    )
}

/// A slider whose whole drag is one undo step.
pub(super) fn history_slider_row(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    value_text: String,
    t: &Theme,
    apply: fn(&mut RuneImageEditorState, f32),
    enabled: bool,
) -> El {
    slider_body(
        key, title, value, min, max, value_text, t, apply, enabled, true,
    )
}

fn slider_body(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    value_text: String,
    t: &Theme,
    apply: fn(&mut RuneImageEditorState, f32),
    enabled: bool,
    history: bool,
) -> El {
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let light = t.bg == Color::srgb(0xFFFFFF);
    let ink = if light { t.text } else { Color::WHITE };
    let handle_frac = frac.clamp(0.035, 0.965);
    let mut slider = el()
        .key(key)
        .role("slider")
        .label(title)
        .focusable(true)
        .range_value(value as f64, min as f64, max as f64)
        .range_step(((max - min) / 100.0) as f64)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(32.0)
        .radius(8.0)
        .fill(ink.alpha(0.07))
        .disabled(!enabled)
        .opacity(if enabled { 1.0 } else { 0.42 })
        .on_drag(move |s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if enabled && d.w > 0.0 {
                if history && d.phase == Phase::Down {
                    s.begin_gesture();
                }
                let f = (d.x / d.w).clamp(0.0, 1.0);
                apply(s, min + f * (max - min));
                if history && d.phase == Phase::Up {
                    s.end_gesture();
                }
            }
        })
        .on_step(move |s: &mut RuneImageEditorState, steps, _: &mut Tx| {
            if enabled {
                let step = (max - min) / 100.0;
                let next = (value + step * steps as f32).clamp(min, max);
                apply(s, next);
            }
        });
    if frac > 0.0 {
        slider = slider.child(
            el().absolute(0.0, 0.0)
                .w_frac(frac)
                .h_full()
                .radius(8.0)
                .fill(ink.alpha(0.12))
                .inert(),
        );
    }
    slider
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .child(
                    row()
                        .w_frac(handle_frac)
                        .h_full()
                        .items_center()
                        .justify_end()
                        .child(el().size(2.0, 14.0).radius(1.0).fill(ink.alpha(0.82))),
                )
                .inert(),
        )
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .px(14.0)
                .items_center()
                .justify_between()
                .inert()
                .child(label(title, 12.0, 500.0, ink.alpha(0.72)))
                .child(label(&value_text, 12.0, 500.0, ink.alpha(0.72))),
        )
}

pub(super) fn sidebar_scroll(key: &'static str, content: El) -> El {
    rune::col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(content)
}
