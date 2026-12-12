use gtk4::{gdk, prelude::*, DrawingArea, GestureClick, GestureDrag, Widget};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::MotionRuntime;
use crate::i18n::t;

/// Side of the placement pad, in CSS pixels. The inspector stacks Position,
/// Size, and Inset on one compact row, so the pad has to hold its own at that
/// width without a card thumbnail.
const PAD_SIDE: i32 = 54;
/// Padding between the widget edge and the normalized canvas rectangle.
const PAD_INSET: f64 = 5.0;
/// How close a pointer must be to an edge or the centre for it to snap.
const SNAP: f64 = 0.06;

/// Placement indicator for the Motion watermark.
///
/// The pad is a normalized canvas: a click or drag maps to `(0, 0)` at the
/// top-left and `(1, 1)` at the bottom-right, the same space the compositor
/// reads. It paints only the canvas and a handle, not the source thumbnail,
/// so the control stays a square at the compact sidebar width. Edges and the
/// centre snap, and a double click returns the mark to the centre.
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
        area.set_size_request(PAD_SIDE, PAD_SIDE);
        area.set_halign(gtk4::Align::Center);
        area.set_valign(gtk4::Align::Center);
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
        drag.connect_drag_begin({
            let pad = pad.clone();
            move |_, _, _| {
                pad.dragged.set(false);
            }
        });
        drag.connect_drag_update({
            let pad = pad.clone();
            move |gesture, dx, dy| {
                let Some((start_x, start_y)) = gesture.start_point() else {
                    return;
                };
                pad.dragged.set(true);
                pad.pending.set(None);
                let (x, y) = pad.point_to_normalized(start_x + dx, start_y + dy);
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
        let inner_w = (width - PAD_INSET * 2.0).max(1.0);
        let inner_h = (height - PAD_INSET * 2.0).max(1.0);
        (
            snap(((point_x - PAD_INSET) / inner_w).clamp(0.0, 1.0)),
            snap(((point_y - PAD_INSET) / inner_h).clamp(0.0, 1.0)),
        )
    }

    fn draw(&self, widget: &DrawingArea, context: &gtk4::cairo::Context, width: i32, height: i32) {
        let width = f64::from(width.max(1));
        let height = f64::from(height.max(1));
        let light = widget_is_light(widget);
        rounded_rect(context, 0.0, 0.0, width, height, 10.0);
        if light {
            context.set_source_rgba(0.07, 0.09, 0.12, 0.10);
        } else {
            context.set_source_rgba(1.0, 1.0, 1.0, 0.10);
        }
        context.fill().ok();

        let inner_w = (width - PAD_INSET * 2.0).max(1.0);
        let inner_h = (height - PAD_INSET * 2.0).max(1.0);
        rounded_rect(context, PAD_INSET, PAD_INSET, inner_w, inner_h, 7.0);
        if light {
            context.set_source_rgba(0.07, 0.09, 0.12, 0.16);
        } else {
            context.set_source_rgba(1.0, 1.0, 1.0, 0.16);
        }
        context.set_line_width(1.0);
        context.stroke().ok();

        // A faint centre cross makes the snap target visible without turning
        // the small pad into a busy thumbnail.
        if light {
            context.set_source_rgba(0.07, 0.09, 0.12, 0.10);
        } else {
            context.set_source_rgba(1.0, 1.0, 1.0, 0.10);
        }
        context.set_line_width(1.0);
        context.move_to(width * 0.5, PAD_INSET);
        context.line_to(width * 0.5, height - PAD_INSET);
        context.stroke().ok();
        context.move_to(PAD_INSET, height * 0.5);
        context.line_to(width - PAD_INSET, height * 0.5);
        context.stroke().ok();

        let position = self
            .runtime
            .try_borrow()
            .ok()
            .map(|runtime| super::watermark::canvas_settings(&runtime.motion.watermark).position)
            .unwrap_or((0.5, 0.5));
        let px = PAD_INSET + position.0.clamp(0.0, 1.0) * inner_w;
        let py = PAD_INSET + position.1.clamp(0.0, 1.0) * inner_h;

        // The handle carries the same warm accent the Motion tool uses, with
        // a light ring so it reads on both themes and over the faint cross.
        context.arc(px, py, 5.2, 0.0, std::f64::consts::TAU);
        if light {
            context.set_source_rgb(1.0, 0.98, 0.96);
        } else {
            context.set_source_rgb(0.08, 0.09, 0.11);
        }
        context.fill().ok();
        context.arc(px, py, 3.4, 0.0, std::f64::consts::TAU);
        context.set_source_rgb(0.98, 0.43, 0.18);
        context.fill().ok();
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

fn widget_is_light(widget: &impl gtk4::glib::object::IsA<Widget>) -> bool {
    let mut current = Some(widget.clone().upcast::<Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

fn rounded_rect(
    context: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    crate::capture::editor::render::rounded_rect_path(context, x, y, width, height, radius);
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
