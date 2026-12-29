use gtk4::{gdk, prelude::*, DrawingArea, GestureClick, GestureDrag};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::MotionRuntime;
use crate::i18n::t;

use crate::capture::editor::ui_support::{ui_px, ui_px_f};

/// Leave space to reach edge positions without having to hit the border.
const PAD_INSET: f64 = 10.0;
/// How close a pointer must be to an edge or the centre for it to snap.
const SNAP: f64 = 0.06;

/// Placement indicator for the Motion watermark.
///
/// The pad is a normalized canvas: a click or drag maps to `(0, 0)` at the
/// top-left and `(1, 1)` at the bottom-right, the same space the compositor
/// reads. The mark itself is the handle. Edges and the centre snap, and a double click
/// returns the mark to the centre.
#[derive(Clone)]
pub(in crate::capture::editor::window) struct MotionWatermarkPad {
    area: gtk4::glib::WeakRef<DrawingArea>,
    runtime: Rc<RefCell<MotionRuntime>>,
    listeners: Rc<RefCell<Vec<Rc<dyn Fn(f64, f64)>>>>,
    chosen_listeners: Rc<RefCell<Vec<Rc<dyn Fn(f64, f64)>>>>,
    interaction_ended: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
    pending: Rc<Cell<Option<(f64, f64)>>>,
    dragged: Rc<Cell<bool>>,
}

impl MotionWatermarkPad {
    pub(super) fn new(runtime: Rc<RefCell<MotionRuntime>>) -> (Self, DrawingArea) {
        let area = DrawingArea::new();
        area.set_size_request(-1, ui_px(110.0));
        area.set_halign(gtk4::Align::Fill);
        area.set_valign(gtk4::Align::Fill);
        area.add_css_class("editor-motion-position-pad");
        area.add_css_class("editor-motion-watermark-pad");
        area.set_tooltip_text(Some(&t(
            "Click or drag to place the watermark; double-click to center it",
        )));
        area.set_cursor(gdk::Cursor::from_name("crosshair", None).as_ref());

        let pad = Self {
            area: area.downgrade(),
            runtime,
            listeners: Rc::new(RefCell::new(Vec::new())),
            chosen_listeners: Rc::new(RefCell::new(Vec::new())),
            interaction_ended: Rc::new(RefCell::new(Vec::new())),
            pending: Rc::new(Cell::new(None)),
            dragged: Rc::new(Cell::new(false)),
        };
        area.set_draw_func({
            let pad = pad.clone();
            move |widget, context, width, height| pad.draw(widget, context, width, height)
        });

        let click = GestureClick::new();
        click.set_button(1);
        click.connect_pressed({
            let pad = pad.clone();
            move |_, n_press, x, y| {
                if n_press >= 2 {
                    pad.pending.set(None);
                    pad.notify_chosen(0.5, 0.5);
                } else {
                    pad.pending.set(Some((x, y)));
                }
            }
        });
        click.connect_released({
            let pad = pad.clone();
            move |_, _, _, _| {
                let pending = pad.pending.take();
                if pad.dragged.replace(false) {
                    return;
                }
                let Some((x, y)) = pending else {
                    return;
                };
                let (x, y) = pad.point_to_normalized(x, y);
                pad.notify_chosen(x, y);
            }
        });
        area.add_controller(click);

        let drag = GestureDrag::new();
        drag.set_button(1);
        let origin = Rc::new(Cell::new((0.0, 0.0)));
        drag.connect_drag_begin({
            let pad = pad.clone();
            let origin = origin.clone();
            move |_, _, _| {
                origin.set(
                    super::watermark::canvas_settings(&pad.runtime.borrow().motion.watermark)
                        .position,
                );
                pad.dragged.set(false);
            }
        });
        drag.connect_drag_update({
            let pad = pad.clone();
            move |gesture, dx, dy| {
                let Some(area) = gesture.widget() else { return };
                pad.dragged.set(true);
                pad.pending.set(None);
                let inset = ui_px_f(PAD_INSET);
                let (x, y) = origin.get();
                let (x, y) = pad.point_to_normalized(
                    inset + x * (f64::from(area.width()) - 2.0 * inset) + dx,
                    inset + y * (f64::from(area.height()) - 2.0 * inset) + dy,
                );
                pad.notify(x, y);
            }
        });
        drag.connect_drag_end({
            let pad = pad.clone();
            move |_, _, _| {
                pad.dragged.set(false);
                for listener in pad.interaction_ended.borrow().iter().cloned() {
                    listener();
                }
            }
        });
        area.add_controller(drag);

        (pad, area)
    }

    pub(super) fn connect_value_changed(&self, listener: impl Fn(f64, f64) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(listener));
    }

    /// A click or double click, which lands as one undoable step.
    pub(super) fn connect_position_chosen(&self, listener: impl Fn(f64, f64) + 'static) {
        self.chosen_listeners.borrow_mut().push(Rc::new(listener));
    }

    /// Called once a drag lets go, so the caller can leave its live preview.
    pub(super) fn connect_interaction_ended(&self, listener: impl Fn() + 'static) {
        self.interaction_ended.borrow_mut().push(Rc::new(listener));
    }

    fn notify(&self, x: f64, y: f64) {
        for listener in self.listeners.borrow().iter().cloned() {
            listener(x, y);
        }
        if let Some(area) = self.area.upgrade() {
            area.queue_draw();
        }
    }

    fn notify_chosen(&self, x: f64, y: f64) {
        for listener in self.chosen_listeners.borrow().iter().cloned() {
            listener(x, y);
        }
        if let Some(area) = self.area.upgrade() {
            area.queue_draw();
        }
    }

    fn point_to_normalized(&self, point_x: f64, point_y: f64) -> (f64, f64) {
        let Some(area) = self.area.upgrade() else {
            return (0.5, 0.5);
        };
        let width = f64::from(area.width().max(1));
        let height = f64::from(area.height().max(1));
        let inset = ui_px_f(PAD_INSET);
        let inner_w = (width - inset * 2.0).max(1.0);
        let inner_h = (height - inset * 2.0).max(1.0);
        (
            snap(((point_x - inset) / inner_w).clamp(0.0, 1.0)),
            snap(((point_y - inset) / inner_h).clamp(0.0, 1.0)),
        )
    }

    fn draw(&self, widget: &DrawingArea, context: &gtk4::cairo::Context, width: i32, height: i32) {
        let width = f64::from(width.max(1));
        let height = f64::from(height.max(1));
        use super::super::motion_render::{paint_canvas_watermark, MotionStage};
        let Ok(runtime) = self.runtime.try_borrow() else {
            return;
        };
        let mut sample = super::watermark::canvas_settings(&runtime.motion.watermark);
        // Magnify small marks in this positioning aid only. The main canvas
        // and export continue to use the exact size typed by the user.
        sample.size = sample.size.max(0.32);
        sample.enabled = true;
        crate::capture::editor::render::rounded_rect_path(
            context,
            0.0,
            0.0,
            width,
            height,
            ui_px_f(9.0),
        );
        context.clip();
        let base = if sample.dark { 0.85 } else { 0.17 };
        context.set_source_rgb(base, base, base);
        let _ = context.paint();
        if widget.state_flags().contains(gtk4::StateFlags::PRELIGHT) || self.dragged.get() {
            context.set_source_rgba(0.5, 0.5, 0.5, 0.55);
            context.set_line_width(1.0);
            context.set_dash(&[3.0, 4.0], 0.0);
            context.move_to(width / 2.0, 0.0);
            context.line_to(width / 2.0, height);
            context.move_to(0.0, height / 2.0);
            context.line_to(width, height / 2.0);
            let _ = context.stroke();
            context.set_dash(&[], 0.0);
        }
        paint_canvas_watermark(
            context,
            MotionStage::rect_at(0.0, 0.0, width, height),
            &sample,
            runtime.watermark_surface.as_ref(),
        );
    }
}

fn snap(value: f64) -> f64 {
    if (value - 0.5).abs() <= SNAP {
        0.5
    } else if value <= SNAP {
        0.0
    } else if value >= 1.0 - SNAP {
        1.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::snap;

    #[test]
    fn positions_snap_to_edges_and_the_centre() {
        assert_eq!(snap(0.0), 0.0);
        assert_eq!(snap(0.55), 0.5);
        assert_eq!(snap(0.42), 0.42);
        assert_eq!(snap(0.97), 1.0);
        assert_eq!(snap(-3.0), 0.0);
        assert_eq!(snap(4.0), 1.0);
    }
}
