//! Canvas workspace: checkerboard, rendered preview, floating toolbar and
//! floating zoom/history controls.

use crate::i18n;
use rune::{el, row, Cursor, El, Phase, Pixels, PointerButton, SurfaceFit, Tx};

use super::icons::Icon;
use super::theme::{self, Theme};
use super::widgets;
use super::{toolbar, RuneImageEditorState};

pub(super) const FRAME_RADIUS: f32 = 24.0;

pub(super) fn canvas_area(s: &RuneImageEditorState, t: &Theme, dark: bool) -> El {
    let canvas = el()
        .key("canvas")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .fill(t.bg)
        .clip_rounded(0.0)
        .cursor(if s.motion.active() && !s.sampling_fill() {
            s.motion.title_cursor()
        } else if s.space_held {
            Cursor::Grab
        } else {
            s.cursor
        })
        .on_pointer_move_local(|s: &mut RuneImageEditorState, p, tx: &mut Tx| {
            let title = s.motion.active() && s.hover_title(p.x, p.y);
            if !s.hover(p.x, p.y) && !title {
                tx.live_only();
            }
        })
        .on_layout_tx(|s: &mut RuneImageEditorState, rect, _: &mut Tx| {
            let size = [rect[2], rect[3]];
            if (s.canvas_size[0] - size[0]).abs() > 0.5 || (s.canvas_size[1] - size[1]).abs() > 0.5
            {
                s.canvas_size = size;
            }
        })
        // The right button drags the view, as in the other editor, and puts
        // an armed eyedropper away.
        .pointer_buttons([PointerButton::Primary, PointerButton::Secondary])
        .on_drag(|s: &mut RuneImageEditorState, d, tx: &mut Tx| {
            let secondary = tx.button() == PointerButton::Secondary;
            if secondary && d.phase == Phase::Down && s.stop_sampling() {
                d.data = 2.0;
                return;
            }
            if d.data == 2.0 {
                return;
            }
            if s.motion.active() {
                if secondary {
                    return;
                }
                if d.phase == Phase::Down {
                    if s.sample_fill_color(d.x, d.y) {
                        return;
                    }
                    s.close_menu();
                }
                s.drag_title(d.phase, (d.x, d.y), (d.dx, d.dy), d.cancelled(), tx);
                return;
            }
            match d.phase {
                Phase::Down => {
                    if s.space_held || secondary {
                        s.close_menu();
                        s.pan_start = s.pan;
                        d.data = 1.0;
                    } else {
                        s.pointer_down(d.x, d.y, d.clicks, d.press_mods.shift);
                        s.hover(d.x, d.y);
                    }
                }
                Phase::Move => {
                    if d.data == 1.0 {
                        s.pan = [s.pan_start[0] + d.dx, s.pan_start[1] + d.dy];
                    } else {
                        s.pointer_move(d.x, d.y, d.press_mods.shift);
                        s.hover(d.x, d.y);
                    }
                }
                Phase::Up => {
                    if d.data != 1.0 {
                        s.pointer_up(d.x, d.y, d.cancelled());
                        s.hover(d.x, d.y);
                    } else if d.cancelled() {
                        s.pan = s.pan_start;
                    }
                }
            }
        });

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
            let layer = |key: &'static str, pixels: &Pixels| {
                el().key(key)
                    .size(w, h)
                    .radius(s.frame_radius())
                    .pixels_fit(pixels, SurfaceFit::Stretch)
            };
            // Keep the guide behind the picture so the tint only reaches
            // transparent pixels. The same guide stays up during playback.
            let canvas = if s.transparent_frame() {
                canvas.child(
                    el().key("frame-guide")
                        .absolute(x, y)
                        .size(w, h)
                        .radius(FRAME_RADIUS)
                        .fill(t.text.alpha(0.025))
                        .border(1.0, t.swatch_ring)
                        .inert(),
                )
            } else {
                canvas
            };
            let canvas = if s.layered {
                canvas.child(layer("backdrop", &s.backdrop).absolute(x, y))
            } else {
                canvas
            };
            // In Motion the card moves aside for the titles, as in the video,
            // and the frame crops it. A picture that holds its own backdrop
            // arrives with the card already moved.
            let shift = s
                .motion
                .card_shift(s.title_scene())
                .filter(|_| s.layered)
                .unwrap_or_default();
            canvas.child(
                el().key("card-frame")
                    .absolute(x, y)
                    .size(w, h)
                    .clip_rounded(s.frame_radius())
                    .child(layer("image", &s.pixels).absolute(shift.x as f32, shift.y as f32)),
            )
        } else {
            canvas
        };
        let canvas = match s.paint_overlay() {
            Some(layer) => canvas.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(layer, SurfaceFit::Fill)
                    .inert(),
            ),
            None => canvas,
        };
        // Draws nothing: it turns the input method on while a block is open.
        let canvas = match s.text_caret_on_screen() {
            Some((key, x, y, height)) => canvas.child(
                el().key(key)
                    .absolute(x, y)
                    .size(1.0, height.max(1.0))
                    .ime_cursor(),
            ),
            None => canvas,
        };
        match s.studio_mark() {
            Some(mark) => {
                let [x, y, w, h] = mark.bounds;
                canvas.child(
                    el().key("studio-mark")
                        .absolute(x, y)
                        .size(w, h)
                        .pixels_fit(&mark.pixels, SurfaceFit::Stretch)
                        .inert(),
                )
            }
            None => canvas,
        }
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
                .child(if s.motion.active() {
                    super::options::frame_bar(s, t)
                } else {
                    toolbar::toolbar(s, t)
                }),
        );
        if s.motion.active() {
            return overlay;
        }
        if let Some(bar) = super::options::bar(s, t) {
            overlay = overlay.child(
                row()
                    .pin(Some(0.0), Some(super::options::BAR_TOP), Some(0.0), None)
                    .justify_center()
                    .child(bar),
            );
        }
        overlay = overlay.child(
            row()
                .pin(Some(0.0), None, Some(0.0), Some(theme::FLOAT_MARGIN))
                .justify_center()
                .child(super::options::frame_bar(s, t)),
        );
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
                .child(widgets::label(
                    &i18n::t("Drop an image here"),
                    15.0,
                    600.0,
                    t.text,
                ))
                .child(widgets::label(
                    &i18n::t("or open a file to start editing"),
                    13.0,
                    400.0,
                    t.text_secondary,
                ))
                .child(
                    widgets::text_button("open-image", i18n::t("Open image"), t, true)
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
            widgets::plain_icon_button("zoom-minus", Icon::Minus, &i18n::t("Zoom out"), t)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.zoom_out()),
        )
        .child(
            el().key("zoom-reset")
                .role("button")
                .label(i18n::t("Fit to screen"))
                .help(i18n::t("Fit to screen"))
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
            widgets::plain_icon_button("zoom-plus", Icon::Plus, &i18n::t("Zoom in"), t)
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
            widgets::plain_icon_button("history-undo", Icon::Undo, &i18n::t("Undo"), t)
                .opacity(if can_undo { 1.0 } else { 0.35 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.undo()),
        )
        .child(
            widgets::plain_icon_button("history-redo", Icon::Redo, &i18n::t("Redo"), t)
                .opacity(if can_redo { 1.0 } else { 0.35 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.redo()),
        )
        .child(
            widgets::plain_icon_button(
                "history-delete",
                Icon::Trash,
                &i18n::t("Delete selected"),
                t,
            )
            .opacity(if can_delete { 1.0 } else { 0.35 })
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.delete_selected()),
        )
}
