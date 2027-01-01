//! Small shared Rune controls used by the editor chrome.

use rune::{col, el, row, text, Color, Cursor, El, Phase, ScrollSpec, TextStyle, Tx};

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

pub(crate) fn label(s: &str, size: f32, weight: f32, color: Color) -> El {
    text(s.to_string())
        .font(TextStyle::new(size, weight))
        .color(color)
}

pub(crate) fn icon_button(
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

pub(crate) fn plain_icon_button(
    key: &'static str,
    kind: Icon,
    label: &'static str,
    t: &Theme,
) -> El {
    icon_button(key, kind, label, false, t)
}

pub(crate) fn navigation(key: &'static str, t: &Theme) -> El {
    row()
        .key(key)
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(2.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
}

pub(crate) fn navigation_tab(
    key: &'static str,
    name: &'static str,
    active: bool,
    t: &Theme,
    glyph: impl FnOnce(Color) -> El,
) -> El {
    // Inverted on dark chrome; on light, a soft wash like the GTK editor's.
    let (fill, ink) = match (active, t.is_light()) {
        (false, _) => (Color::TRANSPARENT, t.text_secondary),
        (true, false) => (t.text, t.panel),
        (true, true) => (t.selected, t.text),
    };

    col()
        .key(key)
        .role("button")
        .label(name)
        .checked(active)
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .h(44.0)
        .gap(3.0)
        .center()
        .radius(7.0)
        .fill(fill)
        .hover(if active { fill } else { t.hover })
        .cursor(Cursor::Pointer)
        .child(glyph(ink))
        .child(label(name, 11.0, 500.0, ink))
}

pub(crate) fn toggle_button(key: &'static str, label_text: &str, on: bool, t: &Theme) -> El {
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

pub(crate) fn text_button(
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

pub(crate) fn divider(t: &Theme) -> El {
    el().w(1.0).h(22.0).mx(6.0).fill(t.border)
}

pub(crate) fn vdivider(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.border)
}

pub(crate) fn sidebar(t: &Theme) -> El {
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

pub(crate) fn sidebar_scroll(key: &'static str, content: El) -> El {
    rune::col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(content)
}

/// Horizontal padding of a sidebar section.
pub(super) const INSET: f32 = 16.0;
/// The label column of a property row. A longer label widens it, and wraps
/// past the maximum, so translations never run into the control.
const LABEL_WIDTH: f32 = 92.0;
const LABEL_MAX_WIDTH: f32 = 120.0;
pub(super) const FIELD_HEIGHT: f32 = 28.0;
pub(super) const FIELD_RADIUS: f32 = 6.0;

/// A block of the inspector. Spacing and its heading set it apart.
pub(crate) fn panel_section(key: impl Into<String>, _t: &Theme) -> El {
    col().key(key.into()).w_full().px(INSET)
}

/// A hairline above a block that starts a different kind of thing.
pub(crate) fn group_divider(t: &Theme) -> El {
    el().w_full().h(1.0).my(4.0).fill(t.border)
}

pub(crate) fn section_header(title: &str, t: &Theme) -> El {
    row()
        .w_full()
        .h(40.0)
        .items_center()
        .justify_between()
        .child(label(title, 12.0, 600.0, t.text))
}

pub(super) fn property_label(title: &str, t: &Theme) -> El {
    row()
        .min_w(LABEL_WIDTH)
        .max_w(LABEL_MAX_WIDTH)
        .min_h(FIELD_HEIGHT)
        .pr(8.0)
        .items_center()
        .child(label(title, 12.0, 400.0, t.text_secondary).wrap())
}

pub(crate) fn property_row(title: &str, control: El, t: &Theme) -> El {
    row()
        .w_full()
        .child(property_label(title, t))
        .child(row().grow(1.0).min_w(0.0).child(control))
}

pub(super) fn field_fill(t: &Theme) -> Color {
    ink_color(t).alpha(0.065)
}

/// A labelled field that is dragged like a slider and reads like a value box.
pub(super) fn field_slider(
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
    let field = slider_field(
        key, title, value, min, max, value_text, t, apply, enabled, history,
    );
    property_row(title, field, t).opacity(if enabled { 1.0 } else { 0.42 })
}

pub(super) fn slider_field(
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
    value_field(
        key,
        title,
        value,
        min,
        max,
        value_text,
        t,
        enabled,
        move |s: &mut RuneImageEditorState, v, phase| {
            // Keep a continuous image edit in a single undo step.
            if history && phase == Some(Phase::Down) {
                s.begin_gesture();
            }
            apply(s, v);
            if history && phase == Some(Phase::Up) {
                s.end_gesture();
            }
        },
    )
}

pub(crate) fn value_field<S: 'static>(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    value_text: String,
    t: &Theme,
    enabled: bool,
    apply: impl Fn(&mut S, f32, Option<Phase>) + Copy + 'static,
) -> El {
    let ink = ink_color(t);
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let step = (max - min) / 100.0;
    let mut field = el()
        .key(key)
        .role("slider")
        .label(title)
        .focusable(true)
        .range_value(value as f64, min as f64, max as f64)
        .range_step(step as f64)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(FIELD_HEIGHT)
        .radius(FIELD_RADIUS)
        .fill(field_fill(t))
        .disabled(!enabled)
        .on_drag(move |s: &mut S, d, _: &mut Tx| {
            if enabled && d.w > 0.0 {
                let f = (d.x / d.w).clamp(0.0, 1.0);
                apply(s, min + f * (max - min), Some(d.phase));
            }
        })
        .on_step(move |s: &mut S, steps, _: &mut Tx| {
            if enabled {
                apply(s, (value + step * steps as f32).clamp(min, max), None);
            }
        });
    if frac > 0.0 {
        field = field.child(
            el().absolute(0.0, 0.0)
                .w_frac(frac)
                .h_full()
                .radius(FIELD_RADIUS)
                .fill(ink.alpha(0.08))
                .inert(),
        );
    }
    field = field.child(
        row()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(9.0)
            .items_center()
            .inert()
            .child(label(&value_text, 12.0, 500.0, t.text)),
    );
    field
}

pub(crate) fn segment_tray(key: &'static str, t: &Theme) -> El {
    row()
        .key(key)
        .w_full()
        .padding(2.0)
        .gap(2.0)
        .radius(FIELD_RADIUS + 2.0)
        .fill(field_fill(t))
}

pub(super) fn segment(key: impl Into<String>, title: &'static str, active: bool, t: &Theme) -> El {
    let ink = ink_color(t);
    let fill = if active {
        ink.alpha(0.11)
    } else {
        Color::TRANSPARENT
    };
    el().key(key.into())
        .role("button")
        .label(title)
        .checked(active)
        .focusable(true)
        .h(FIELD_HEIGHT - 4.0)
        .radius(FIELD_RADIUS)
        .fill(fill)
        .hover(if active { fill } else { ink.alpha(0.05) })
        .press(ink.alpha(0.14))
        .center()
        .cursor(Cursor::Pointer)
}

pub(crate) fn segment_button(
    key: impl Into<String>,
    title: &'static str,
    active: bool,
    t: &Theme,
) -> El {
    segment(key, title, active, t).child(label(
        title,
        12.0,
        500.0,
        if active { t.text } else { t.text_muted },
    ))
}

pub(super) fn ink_color(t: &Theme) -> Color {
    if t.bg == Color::srgb(0xFFFFFF) {
        t.text
    } else {
        Color::WHITE
    }
}
