//! Left Colors tab: palette, custom slots, opacity, and screen sampling.

use rune::{col, el, row, Color, Cursor, El, Tx};

use crate::capture::editor::color::DRAW_COLORS;
use crate::capture::editor::types::Tool;

use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;

pub(super) fn colors_panel(s: &RuneImageEditorState, t: &Theme) -> El {
    let helper = if s.active_tool() == Tool::Background {
        "Choose the solid color used when Background is set to plain color"
    } else {
        "Choose a color for the active tool"
    };
    let mut content = col()
        .key("colors-content")
        .w_full()
        .px(16.0)
        .pt(4.0)
        .pb(16.0)
        .gap(12.0)
        .child(widgets::label(helper, 11.0, 400.0, t.text_secondary).wrap())
        .child(
            col()
                .key("colors-current")
                .w_full()
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(row().grow(1.0).child(widgets::label(
                            "Color",
                            12.0,
                            600.0,
                            t.text_secondary,
                        )))
                        .child(action_button("color-edit", "Edit", t).on_press(
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                if !s.color_picker_open() {
                                    s.toggle_color_picker();
                                }
                            },
                        )),
                )
                .child(opacity_row(s, t)),
        )
        .child(palette_section(s, t))
        .child(custom_section(s, t));

    let mut actions = col()
        .key("colors-actions")
        .w_full()
        .gap(8.0)
        .child(
            action_button("add-current-color", "+ Add current color", t)
                .w_full()
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.add_current_color()),
        )
        .child(
            action_button("pick-from-screen", "Pick from screen", t)
                .w_full()
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.start_eyedropper()),
        );
    if s.eyedropper_active() {
        actions = actions.child(widgets::label(
            "Click the canvas to pick a color",
            11.0,
            500.0,
            t.accent,
        ));
    }
    content = content.child(actions);
    content
}

fn section_caption(title: &str, t: &Theme) -> El {
    widgets::label(title, 10.0, 600.0, t.text_muted)
}

fn action_button(key: &'static str, title: &'static str, t: &Theme) -> El {
    el().key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .h(30.0)
        .px(12.0)
        .radius(6.0)
        .fill(t.card)
        .border(1.0, t.border)
        .hover(t.hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(widgets::label(title, 12.0, 500.0, t.text))
}

fn opacity_row(s: &RuneImageEditorState, t: &Theme) -> El {
    let value = s.active_color().a as f32;
    let frac = value.clamp(0.0, 1.0);
    let track = el()
        .key("colors-opacity-slider")
        .role("slider")
        .label("Opacity")
        .focusable(true)
        .range_value(value as f64, 0.0, 1.0)
        .range_step(0.01)
        .grow(1.0)
        .min_w(0.0)
        .h(20.0)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if d.w > 0.0 {
                s.set_color_opacity((d.x / d.w).clamp(0.0, 1.0));
            }
        })
        .on_step(move |s: &mut RuneImageEditorState, steps, _: &mut Tx| {
            s.set_color_opacity((value + steps as f32 / 100.0).clamp(0.0, 1.0));
        })
        .child(
            el().absolute(0.0, 8.0)
                .w_full()
                .h(4.0)
                .radius(2.0)
                .fill(t.control_track),
        )
        .child(
            row().absolute(0.0, 0.0).w_full().h(20.0).child(
                row()
                    .w_frac(frac.max(0.02))
                    .h(20.0)
                    .items_center()
                    .justify_end()
                    .child(
                        el().size(12.0, 12.0)
                            .radius(6.0)
                            .fill(t.text)
                            .border(2.0, t.accent),
                    ),
            ),
        );
    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(widgets::label("Opacity", 12.0, 600.0, t.text_secondary))
        .child(track)
}

fn palette_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let active = s.active_color();
    let mut grid = col().key("colors-palette-grid").w_full().gap(6.0);
    for (row_index, chunk) in DRAW_COLORS.chunks(6).enumerate() {
        let mut line = row().w_full().gap(6.0);
        for (col_index, color) in chunk.iter().enumerate() {
            let index = row_index * 6 + col_index;
            let selected = *color == active;
            line = line.child(
                el().key(format!("colors-palette-{index}"))
                    .role("button")
                    .label(format!("Color {}", index + 1))
                    .checked(selected)
                    .focusable(true)
                    .grow(1.0)
                    .h(28.0)
                    .radius(6.0)
                    .fill(if selected {
                        t.selected
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(t.hover)
                    .press(t.press)
                    .center()
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                        s.set_color_index(index)
                    })
                    .child(
                        el().size(18.0, 18.0)
                            .radius(7.0)
                            .fill(widgets::draw_color(*color))
                            .border(1.0, t.swatch_ring),
                    ),
            );
        }
        grid = grid.child(line);
    }
    col()
        .key("colors-palette-section")
        .w_full()
        .gap(8.0)
        .child(section_caption("PALETTE", t))
        .child(grid)
}

fn custom_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let active = s.active_color();
    let colors = s.custom_colors();
    let mut grid = col().key("custom-colors-grid").w_full().gap(6.0);
    for (row_index, chunk) in colors.chunks(5).enumerate() {
        let mut line = row().w_full().gap(6.0);
        for (col_index, slot) in chunk.iter().enumerate() {
            let index = row_index * 5 + col_index;
            let selected = slot.is_some_and(|color| color == active);
            let dot = if let Some(color) = slot {
                el().size(18.0, 18.0)
                    .radius(7.0)
                    .fill(widgets::draw_color(*color))
                    .border(1.0, t.swatch_ring)
            } else {
                el().size(18.0, 18.0)
                    .radius(7.0)
                    .fill(t.card)
                    .border(1.0, t.border)
            };
            let button = el()
                .key(format!("custom-color-{index}"))
                .role("button")
                .label(if slot.is_some() {
                    format!("Custom color {}", index + 1)
                } else {
                    format!("Empty custom color slot {}", index + 1)
                })
                .checked(selected)
                .focusable(slot.is_some())
                .w_full()
                .h_full()
                .radius(6.0)
                .fill(if selected {
                    t.selected
                } else {
                    Color::TRANSPARENT
                })
                .hover(t.hover)
                .press(t.press)
                .center()
                .child(dot);
            let button = if slot.is_some() {
                button.cursor(Cursor::Pointer).on_press(
                    move |s: &mut RuneImageEditorState, _: &mut Tx| s.apply_custom_color(index),
                )
            } else {
                button
            };
            let mut wrapper = el().grow(1.0).h(28.0).child(button);
            if slot.is_some() {
                wrapper = wrapper.child(
                    el().key(format!("custom-color-remove-{index}"))
                        .role("button")
                        .label("Remove custom color")
                        .help("Remove custom color")
                        .focusable(false)
                        .absolute(27.0, 0.0)
                        .size(14.0, 14.0)
                        .radius(7.0)
                        .fill(t.panel)
                        .border(1.0, t.border_strong)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.remove_custom_color(index)
                        })
                        .child(icons::icon(Icon::Close, 8.0, t.text_secondary)),
                );
            }
            line = line.child(wrapper);
        }
        grid = grid.child(line);
    }
    col()
        .key("custom-colors-section")
        .w_full()
        .gap(8.0)
        .child(section_caption("MY COLORS", t))
        .child(grid)
}
