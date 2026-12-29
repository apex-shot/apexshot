//! Canvas workspace: checkerboard, rendered preview, floating toolbar and
//! floating zoom/history controls.

use rune::{el, row, text_input, Color, Cursor, El, Phase, TextStyle, Tx};

use super::icons::Icon;
use super::theme::{self, Theme};
use super::widgets;
use super::{toolbar, RuneImageEditorState};
use crate::capture::editor::types::{CropAspectRatio, Tool};

const CROP_RATIOS: [CropAspectRatio; 5] = [
    CropAspectRatio::Freeform,
    CropAspectRatio::Original,
    CropAspectRatio::Square,
    CropAspectRatio::FourThree,
    CropAspectRatio::SixteenNine,
];

pub(super) fn canvas_area(s: &RuneImageEditorState, t: &Theme, dark: bool) -> El {
    let cursor = if s.eyedropper_active() || s.eyedropper_dragging() {
        Cursor::Crosshair
    } else {
        match s.active_tool() {
            Tool::Text => Cursor::Text,
            Tool::Select => Cursor::Default,
            Tool::Number => Cursor::Crosshair,
            _ if s.is_drawing_tool() => Cursor::Crosshair,
            _ => Cursor::Grab,
        }
    };
    let canvas = el()
        .key("canvas")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .fill(t.bg)
        .clip_rounded(0.0)
        .cursor(cursor)
        .on_layout_tx(|s: &mut RuneImageEditorState, rect, _: &mut Tx| {
            let size = [rect[2], rect[3]];
            if (s.canvas_size[0] - size[0]).abs() > 0.5 || (s.canvas_size[1] - size[1]).abs() > 0.5
            {
                s.canvas_size = size;
            }
        })
        .on_drag(
            |s: &mut RuneImageEditorState, d, tx: &mut Tx| match d.phase {
                Phase::Down => {
                    if s.eyedropper_active() {
                        s.begin_eyedropper_sample(d.x, d.y);
                    } else {
                        match s.active_tool() {
                            Tool::Text => {
                                s.click_text(d.x, d.y);
                                if s.text_edit_active() {
                                    tx.focus("text-overlay", false);
                                }
                            }
                            Tool::Number => s.click_number(d.x, d.y),
                            Tool::Select => {
                                s.begin_selection_drag(d.x, d.y);
                            }
                            Tool::Crop => {
                                s.begin_crop_drag(d.x, d.y);
                            }
                            _ => {
                                if !(s.is_drawing_tool() && s.begin_drawing(d.x, d.y)) {
                                    s.pan_start = s.pan;
                                }
                            }
                        }
                    }
                }
                Phase::Move => {
                    if s.eyedropper_dragging() {
                        s.sample_color_at(d.x, d.y);
                    } else if s.is_dragging_annotation() {
                        s.update_drawing(d.x, d.y);
                    } else if s.is_selection_dragging() {
                        s.update_selection_drag(d.x, d.y);
                    } else if s.is_crop_dragging() {
                        s.update_crop_drag(d.x, d.y, d.press_mods.shift);
                    } else if !matches!(
                        s.active_tool(),
                        Tool::Text | Tool::Number | Tool::Select | Tool::Crop
                    ) {
                        s.pan = [s.pan_start[0] + d.dx, s.pan_start[1] + d.dy];
                    }
                }
                Phase::Up => {
                    if s.eyedropper_dragging() {
                        s.end_eyedropper();
                    } else if s.is_dragging_annotation() {
                        s.finish_drawing(d.cancelled());
                    } else if s.is_selection_dragging() {
                        s.finish_selection_drag();
                    } else if s.is_crop_dragging() {
                        s.finish_crop_drag();
                    } else if matches!(
                        s.active_tool(),
                        Tool::Text | Tool::Number | Tool::Select | Tool::Crop
                    ) {
                        // Text, Number, Select, and Crop act on press; do not pan.
                    } else if d.cancelled() {
                        s.pan = s.pan_start;
                    } else {
                        s.pan = [s.pan_start[0] + d.dx, s.pan_start[1] + d.dy];
                    }
                }
            },
        );

    let canvas = if s.empty {
        canvas.child(empty_state(t))
    } else {
        let canvas = canvas.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_tile(s.checker(dark), [24.0, 24.0]),
        );
        let canvas = if let Some((x, y, w, h)) = s.image_rect() {
            canvas.child(
                el().key("image")
                    .absolute(x, y)
                    .size(w, h)
                    .pixels(&s.pixels),
            )
        } else {
            canvas
        };
        let canvas = if let Some((x, y, w, h, handles)) = s.selection_overlay() {
            canvas.child(selection_overlay(t, x, y, w, h, &handles))
        } else {
            canvas
        };
        let canvas = if s.active_tool() == Tool::Crop {
            if let Some((x, y, w, h)) = s.crop_screen_rect() {
                canvas.child(crop_overlay(s, t, x, y, w, h))
            } else {
                canvas
            }
        } else {
            canvas
        };
        canvas
    };

    let canvas = if let Some((x, y, w, h)) = s.text_overlay_rect() {
        canvas.child(
            el().absolute(x, y)
                .w(w)
                .h(h)
                .fill(t.card)
                .radius(6.0)
                .border(1.0, t.accent)
                .child(
                    text_input(&s.text_edit, TextStyle::new(14.0, 400.0))
                        .key("text-overlay")
                        .w_full()
                        .h_full()
                        .px(8.0)
                        .py(6.0)
                        .color(t.text)
                        .on_edit(|s: &mut RuneImageEditorState| &mut s.text_edit)
                        .on_submit(|s: &mut RuneImageEditorState, _: &mut Tx| s.commit_text_edit())
                        .on_escape(|s: &mut RuneImageEditorState, _: &mut Tx| s.cancel_text_edit()),
                ),
        )
    } else {
        canvas
    };

    let mut overlay = el()
        .key("canvas-workspace")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .fill(t.bg)
        .clip_rounded(0.0)
        .child(canvas);

    if !s.empty {
        overlay = overlay.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(theme::TOP_CHROME_HEIGHT)
                .window_drag(),
        );
        overlay = overlay.child(
            row()
                .pin(Some(0.0), Some(theme::TOOLBAR_TOP), Some(0.0), None)
                .justify_center()
                .child(toolbar::toolbar(s, t)),
        );
        if s.active_tool() == Tool::Crop {
            overlay = overlay.child(
                row()
                    .pin(Some(0.0), Some(theme::TOOLBAR_TOP + 54.0), Some(0.0), None)
                    .justify_center()
                    .child(crop_controls(s, t)),
            );
        }
        overlay = overlay
            .child(
                row()
                    .pin(
                        Some(theme::FLOAT_MARGIN),
                        None,
                        None,
                        Some(theme::FLOAT_MARGIN),
                    )
                    .child(zoom_control(s, t)),
            )
            .child(
                row()
                    .pin(
                        None,
                        None,
                        Some(theme::FLOAT_MARGIN),
                        Some(theme::FLOAT_MARGIN),
                    )
                    .child(history_control(s, t)),
            );
    }
    overlay
}

fn selection_overlay(t: &Theme, x: f32, y: f32, w: f32, h: f32, handles: &[(f32, f32)]) -> El {
    let mut overlay = el().key("selection-overlay").absolute(x, y).size(w, h);
    overlay = overlay.child(el().absolute(0.0, 0.0).size(w, h).border(1.5, t.accent));
    for &(hx, hy) in handles {
        overlay = overlay.child(
            el().absolute(hx - x - 4.0, hy - y - 4.0)
                .size(8.0, 8.0)
                .radius(2.0)
                .fill(t.accent)
                .border(1.0, Color::srgba_u8(255, 255, 255, 255)),
        );
    }
    overlay
}

fn crop_overlay(s: &RuneImageEditorState, t: &Theme, x: f32, y: f32, w: f32, h: f32) -> El {
    let (canvas_w, canvas_h) = (s.canvas_size[0], s.canvas_size[1]);
    let dim = Color::srgba_u8(0, 0, 0, 120);
    let right = (x + w).min(canvas_w);
    let bottom = (y + h).min(canvas_h);
    let mut overlay = el()
        .key("crop-overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full();
    if y > 0.0 {
        overlay = overlay.child(el().absolute(0.0, 0.0).w(canvas_w).h(y).fill(dim));
    }
    if bottom < canvas_h {
        overlay = overlay.child(
            el().absolute(0.0, bottom)
                .w(canvas_w)
                .h((canvas_h - bottom).max(0.0))
                .fill(dim),
        );
    }
    if x > 0.0 {
        overlay = overlay.child(
            el().absolute(0.0, y)
                .w(x)
                .h((bottom - y).max(0.0))
                .fill(dim),
        );
    }
    if right < canvas_w {
        overlay = overlay.child(
            el().absolute(right, y)
                .w((canvas_w - right).max(0.0))
                .h((bottom - y).max(0.0))
                .fill(dim),
        );
    }
    overlay.child(
        el().absolute(x, y)
            .size(w.max(1.0), h.max(1.0))
            .border(2.0, t.accent),
    )
}

fn crop_controls(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s.crop_ratio();
    let mut bar = widgets::card_row(t)
        .key("crop-controls")
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .items_center();
    for (index, ratio) in CROP_RATIOS.iter().enumerate() {
        bar = bar.child(
            widgets::text_button(
                format!("crop-ratio-{index}"),
                ratio.label(),
                t,
                current == *ratio,
            )
            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_crop_ratio(*ratio)),
        );
    }
    bar.child(widgets::label(
        &s.crop_dimensions_label(),
        12.0,
        500.0,
        t.text_secondary,
    ))
    .child(
        widgets::text_button("crop-cancel", "Cancel", t, false)
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.cancel_crop()),
    )
    .child(
        widgets::text_button("crop-apply", "Apply", t, true)
            .disabled(!s.can_apply_crop())
            .opacity(if s.can_apply_crop() { 1.0 } else { 0.45 })
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.apply_crop()),
    )
}

fn empty_state(t: &Theme) -> El {
    el().key("empty-state")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .child(
            rune::col()
                .gap(10.0)
                .center()
                .child(widgets::label("Drop an image here", 15.0, 600.0, t.text))
                .child(widgets::label(
                    "or open a file to start editing",
                    13.0,
                    400.0,
                    t.text_secondary,
                ))
                .child(
                    widgets::text_button("open-image", "Open image", t, true)
                        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.choose_image(tx)),
                ),
        )
}

fn zoom_control(s: &RuneImageEditorState, t: &Theme) -> El {
    let percent = s.zoom_percent();
    widgets::card_row(t)
        .key("zoom-control")
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .items_center()
        .child(
            widgets::plain_icon_button("zoom-minus", Icon::Minus, "Zoom out", t)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.zoom_out()),
        )
        .child(
            el().key("zoom-reset")
                .role("button")
                .label("Fit to screen")
                .help("Fit to screen")
                .focusable(true)
                .h(34.0)
                .px(10.0)
                .radius(5.0)
                .hover(t.hover)
                .press(t.press)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.zoom_fit())
                .child(widgets::label(
                    &format!("{percent:.0}%"),
                    12.0,
                    600.0,
                    t.text,
                )),
        )
        .child(
            widgets::plain_icon_button("zoom-plus", Icon::Plus, "Zoom in", t)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.zoom_in()),
        )
}

fn history_control(s: &RuneImageEditorState, t: &Theme) -> El {
    let (can_undo, can_redo) = s.history_availability();
    let can_delete = s.can_delete_selected();
    widgets::card_row(t)
        .key("history-control")
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .items_center()
        .child(
            widgets::plain_icon_button("history-undo", Icon::Undo, "Undo", t)
                .opacity(if can_undo { 1.0 } else { 0.35 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.undo()),
        )
        .child(
            widgets::plain_icon_button("history-redo", Icon::Redo, "Redo", t)
                .opacity(if can_redo { 1.0 } else { 0.35 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.redo()),
        )
        .child(
            widgets::plain_icon_button("history-delete", Icon::Trash, "Delete selected", t)
                .opacity(if can_delete { 1.0 } else { 0.35 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.delete_selected()),
        )
}
