use gtk4::{gdk, prelude::*, DrawingArea, EventControllerMotion, GestureDrag, Widget};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct FillSlider {
    area: DrawingArea,
    value: Rc<Cell<f64>>,
    min: Rc<Cell<f64>>,
    max: Rc<Cell<f64>>,
    step: Rc<Cell<f64>>,
    enabled: Rc<Cell<bool>>,
    hovered: Rc<Cell<bool>>,
    dragging: Rc<Cell<bool>>,
    logarithmic: Rc<Cell<bool>>,
    listeners: Rc<RefCell<Vec<Rc<dyn Fn(&FillSlider)>>>>,
    drag_started_listeners: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
    drag_ended_listeners: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
    value_text: Rc<dyn Fn(f64, f64, f64) -> String>,
    label: Rc<RefCell<String>>,
}

impl FillSlider {
    pub(crate) fn new(label: &str) -> Self {
        Self::new_with_value_text(label, |value, min, max| {
            format!(
                "{:.0}",
                ((value - min) / (max - min).max(1e-9) * 100.0).round()
            )
        })
    }

    pub(crate) fn new_with_value_text<F>(label: &str, value_text: F) -> Self
    where
        F: Fn(f64, f64, f64) -> String + 'static,
    {
        let area = DrawingArea::new();
        area.add_css_class("recording-editor-fill-slider");
        area.set_hexpand(true);
        area.set_size_request(-1, 32);
        let slider = Self {
            area: area.clone(),
            value: Rc::new(Cell::new(0.0)),
            min: Rc::new(Cell::new(0.0)),
            max: Rc::new(Cell::new(1.0)),
            step: Rc::new(Cell::new(0.05)),
            enabled: Rc::new(Cell::new(true)),
            hovered: Rc::new(Cell::new(false)),
            dragging: Rc::new(Cell::new(false)),
            logarithmic: Rc::new(Cell::new(false)),
            listeners: Rc::new(RefCell::new(Vec::new())),
            drag_started_listeners: Rc::new(RefCell::new(Vec::new())),
            drag_ended_listeners: Rc::new(RefCell::new(Vec::new())),
            value_text: Rc::new(value_text),
            label: Rc::new(RefCell::new(label.to_string())),
        };
        area.set_draw_func({
            let slider = slider.clone();
            move |widget, cr, width, height| {
                let label = slider.label.borrow().clone();
                slider.draw(widget, cr, width, height, &label);
            }
        });
        let drag = GestureDrag::new();
        drag.set_button(1);
        drag.connect_drag_begin({
            let slider = slider.clone();
            move |gesture, x, _| {
                slider.dragging.set(true);
                slider.area.queue_draw();
                for listener in slider.drag_started_listeners.borrow().iter().cloned() {
                    listener();
                }
                slider.apply_x(gesture, x);
            }
        });
        drag.connect_drag_update({
            let slider = slider.clone();
            move |gesture, dx, _| {
                let Some((start, _)) = gesture.start_point() else {
                    return;
                };
                slider.apply_x(gesture, start + dx);
            }
        });
        drag.connect_drag_end({
            let slider = slider.clone();
            move |_, _, _| {
                slider.dragging.set(false);
                slider.area.queue_draw();
                for listener in slider.drag_ended_listeners.borrow().iter().cloned() {
                    listener();
                }
            }
        });
        area.add_controller(drag);
        let motion = EventControllerMotion::new();
        motion.connect_enter({
            let slider = slider.clone();
            move |_, _, _| {
                slider.hovered.set(true);
                slider.area.queue_draw();
            }
        });
        motion.connect_leave({
            let slider = slider.clone();
            move |_| {
                slider.hovered.set(false);
                slider.area.queue_draw();
            }
        });
        area.add_controller(motion);
        area.set_cursor(gdk::Cursor::from_name("ew-resize", None).as_ref());
        slider
    }

    pub(crate) fn widget(&self) -> DrawingArea {
        self.area.clone()
    }

    pub(crate) fn set_label(&self, label: &str) {
        if *self.label.borrow() != label {
            *self.label.borrow_mut() = label.to_string();
            self.area.queue_draw();
        }
    }

    pub(crate) fn value(&self) -> f64 {
        self.value.get()
    }

    pub(crate) fn set_value(&self, value: f64) {
        let min = self.min.get();
        let max = self.max.get();
        let value = value.clamp(min.min(max), min.max(max));
        self.value.set(value);
        self.area.queue_draw();
        let listeners = self.listeners.borrow().clone();
        for listener in listeners {
            listener(self);
        }
    }

    pub(crate) fn set_range(&self, min: f64, max: f64) {
        self.min.set(min);
        self.max.set(max.max(min + 1e-9));
        self.set_value(self.value.get());
    }

    pub(crate) fn set_increments(&self, step: f64, _page: f64) {
        self.step.set(step.max(0.0));
    }

    /// Space the track logarithmically instead of linearly. Use it for
    /// multiplicative quantities whose range spans an order of magnitude or
    /// more (playback speed, for one): equal pixels then mean equal *ratios*,
    /// so a 0.25x-30x range does not crush every slow-motion value into a few
    /// pixels at the left edge. Call after [`Self::set_range`] so a positive
    /// minimum is already in place.
    pub(crate) fn set_logarithmic(&self, logarithmic: bool) {
        self.logarithmic.set(logarithmic);
        self.area.queue_draw();
    }

    pub(crate) fn set_sensitive(&self, sensitive: bool) {
        self.enabled.set(sensitive);
        self.area.set_sensitive(sensitive);
        if !sensitive {
            self.hovered.set(false);
            self.dragging.set(false);
        }
        self.area.queue_draw();
    }

    pub(crate) fn connect_value_changed<F>(&self, f: F)
    where
        F: Fn(&FillSlider) + 'static,
    {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    pub(crate) fn connect_drag_started(&self, listener: impl Fn() + 'static) {
        self.drag_started_listeners
            .borrow_mut()
            .push(Rc::new(listener));
    }

    pub(crate) fn connect_drag_ended(&self, listener: impl Fn() + 'static) {
        self.drag_ended_listeners
            .borrow_mut()
            .push(Rc::new(listener));
    }

    fn apply_x(&self, gesture: &GestureDrag, x: f64) {
        if !self.enabled.get() {
            return;
        }
        let width = gesture
            .widget()
            .map(|widget| widget.allocated_width().max(1) as f64)
            .unwrap_or(1.0);
        let min = self.min.get();
        let max = self.max.get();
        let t = (x / width).clamp(0.0, 1.0);
        let value = fill_slider_value_from_t(t, min, max, self.logarithmic.get(), self.step.get());
        self.set_value(value);
    }

    fn draw(
        &self,
        widget: &DrawingArea,
        cr: &gtk4::cairo::Context,
        width: i32,
        height: i32,
        label: &str,
    ) {
        let w = width as f64;
        let h = height as f64;
        if w < 8.0 || h < 8.0 {
            return;
        }
        let light = widget_is_light(widget);
        let enabled = if self.enabled.get() { 1.0 } else { 0.42 };
        let hot = self.enabled.get() && (self.hovered.get() || self.dragging.get());
        let active = self.enabled.get() && self.dragging.get();
        let min = self.min.get();
        let max = self.max.get();
        let progress = fill_slider_progress(self.value.get(), min, max, self.logarithmic.get());
        let radius = 8.0;
        let (track_a, fill_a, text_a, handle_a) = if light {
            if active {
                (0.16, 0.28, 0.88, 0.95)
            } else if hot {
                (0.13, 0.22, 0.82, 0.92)
            } else {
                (0.10, 0.16, 0.72, 0.82)
            }
        } else if active {
            (0.12, 0.22, 0.92, 1.0)
        } else if hot {
            (0.10, 0.18, 0.86, 0.95)
        } else {
            (0.07, 0.12, 0.72, 0.82)
        };
        fill_slider_rounded_rect(cr, 0.0, 0.0, w, h, radius);
        if light {
            cr.set_source_rgba(0.11, 0.13, 0.16, track_a * enabled);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, track_a * enabled);
        }
        let _ = cr.fill();

        // Fill covers the track; the handle sits inside it, inset from the
        // trailing rounded edge so it reads as a grabber, not a border.
        let handle_inset = radius;
        let fill_w = progress * w;
        let tick_x =
            (fill_w - handle_inset).clamp(handle_inset, (w - handle_inset).max(handle_inset));
        let show_fill = progress > 0.0;
        if show_fill {
            fill_slider_rounded_rect(cr, 0.0, 0.0, fill_w, h, radius);
            if light {
                cr.set_source_rgba(0.11, 0.13, 0.16, fill_a * enabled);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, fill_a * enabled);
            }
            let _ = cr.fill();
        }

        if light {
            cr.set_source_rgba(0.15, 0.16, 0.18, text_a * enabled);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, text_a * enabled);
        }
        cr.select_font_face(
            crate::typography::UI_FONT_FAMILY,
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(12.0);
        cr.move_to(14.0, h * 0.66);
        let _ = cr.show_text(label);
        let text = (self.value_text)(self.value.get(), min, max);
        if let Ok(ext) = cr.text_extents(&text) {
            cr.move_to(w - 14.0 - ext.width(), h * 0.66);
            let _ = cr.show_text(&text);
        }

        // Draw the marker after text so it can travel over the label/value
        // instead of being trapped inside a reserved text gutter.
        cr.set_line_width(if hot { 2.0 } else { 1.5 });
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        if light {
            cr.set_source_rgba(0.15, 0.16, 0.18, handle_a * enabled);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, handle_a * enabled);
        }
        cr.move_to(tick_x, h * 0.28);
        cr.line_to(tick_x, h * 0.72);
        let _ = cr.stroke();
    }
}

/// Position of `value` along the track as 0..1. Logarithmic sliders space
/// equal ratios evenly; linear sliders space equal differences evenly.
fn fill_slider_progress(value: f64, min: f64, max: f64, logarithmic: bool) -> f64 {
    if logarithmic && min > 0.0 && max > 0.0 {
        let span = (max.ln() - min.ln()).abs().max(1e-9);
        ((value.max(1e-9).ln() - min.ln()) / span).clamp(0.0, 1.0)
    } else {
        ((value - min) / (max - min).max(1e-9)).clamp(0.0, 1.0)
    }
}

/// Value at track position `t` (0..1), snapped to `step` where one is set.
fn fill_slider_value_from_t(t: f64, min: f64, max: f64, logarithmic: bool, step: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let value = if logarithmic && min > 0.0 && max > 0.0 {
        (min.ln() + t * (max.ln() - min.ln())).exp()
    } else {
        min + t * (max - min)
    };
    if step > 1e-9 {
        ((value - min) / step).round() * step + min
    } else {
        value
    }
}

fn fill_slider_rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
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
