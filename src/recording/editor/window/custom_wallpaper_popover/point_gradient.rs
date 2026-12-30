//! The Custom card's Gradient page: up to three colour points on a dimmed
//! preview of the gradient they make.
//!
//! Dragging a point moves where its colour sits in the background; clicking
//! one selects it, and the tint bar, the hex field and the eyedropper below
//! then edit that point's colour. The controls along the plane's foot remove
//! the selected point, add one, and shuffle in a fresh palette.

use crate::capture::editor::ui_support::ui_px_i;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::{
    prelude::*, Box as GtkBox, DrawingArea, Entry, EventControllerFocus, EventControllerMotion,
    Orientation,
};

use super::preview_picker::{PickerSlot, PreviewSampler};
use super::{
    attach_handle_drag, bitmap_to_surface, draw_handle_ring, drawn_size, eyedropper_button,
    hex_string, hsv_to_rgb, parse_hex, rail_grab, rail_value, rgb_to_hsv, rounded_rect,
    spectrum_handle_x, FillOps, HandleDrag, FIELD_RADIUS, HANDLE_RADIUS, SPECTRUM_BAR_THICKNESS,
    SPECTRUM_CONTENT_HEIGHT,
};
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::{
    GradientKind, GradientStop, VideoGradient, MAX_GRADIENT_POINTS, MIN_GRADIENT_STOPS,
};

/// The plane's height; the same as the Color page's plane, so switching tabs
/// does not resize the card.
const PLANE_HEIGHT: i32 = 150;
/// Radius of the selected point's knob, and of the others' smaller dots.
const SELECTED_POINT_RADIUS: f64 = 10.0;
const POINT_RADIUS: f64 = 5.5;
/// How close a press must land to a point to pick it up.
const POINT_GRAB_RADIUS: f64 = 14.0;
/// The controls along the plane's foot: their spacing, the hover chip's size,
/// and how far their centre line sits above the plane's bottom edge.
const CONTROL_SPACING: f64 = 30.0;
const CONTROL_CHIP: f64 = 24.0;
const CONTROL_INSET: f64 = 18.0;
/// The dotted grid's pitch over the plane.
const GRID_PITCH: f64 = 9.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Remove,
    Add,
    Shuffle,
}

const CONTROLS: [Control; 3] = [Control::Remove, Control::Add, Control::Shuffle];

#[derive(Clone)]
pub(super) struct PointGradientPage {
    pub(super) widget: GtkBox,
    pub(super) repaint: Rc<dyn Fn()>,
    /// Make the fill a points gradient: the user picked the Gradient tab.
    pub(super) activate: Rc<dyn Fn()>,
}

/// The current gradient as points. Another kind (a preset gradient, say) is
/// read as two points carrying its end colours, so the page always has
/// something to show and the first edit converts it.
fn points_view(fill: &FillOps) -> VideoGradient {
    let gradient = (fill.get_gradient)();
    if gradient.kind == GradientKind::Points {
        return gradient.normalized();
    }
    let stops = gradient.draw_stops();
    let first = stops
        .first()
        .copied()
        .unwrap_or(GradientStop::new(0.0, 0xF7, 0xC6, 0xD0));
    let last = stops.last().copied().unwrap_or(first);
    VideoGradient {
        kind: GradientKind::Points,
        stops: vec![
            GradientStop::point(0.28, 0.3, first.r, first.g, first.b),
            GradientStop::point(0.72, 0.68, last.r, last.g, last.b),
        ],
        angle_degrees: 0.0,
        reversed: false,
    }
    .normalized()
}

fn control_center(control: Control, w: f64, h: f64) -> (f64, f64) {
    let slot = match control {
        Control::Remove => -1.0,
        Control::Add => 0.0,
        Control::Shuffle => 1.0,
    };
    (w / 2.0 + slot * CONTROL_SPACING, h - CONTROL_INSET)
}

fn control_at(x: f64, y: f64, w: f64, h: f64) -> Option<Control> {
    CONTROLS.into_iter().find(|control| {
        let (cx, cy) = control_center(*control, w, h);
        (x - cx).abs() <= CONTROL_CHIP / 2.0 && (y - cy).abs() <= CONTROL_CHIP / 2.0
    })
}

fn control_enabled(control: Control, count: usize) -> bool {
    match control {
        Control::Remove => count > MIN_GRADIENT_STOPS,
        Control::Add => count < MAX_GRADIENT_POINTS,
        Control::Shuffle => true,
    }
}

/// Where a point is drawn: its spot in the plane, kept inside the plane by the
/// knob's radius so an edge point is never cut off.
fn point_center(point: &GradientStop, w: f64, h: f64, r: f64) -> (f64, f64) {
    (
        (point.position * w).clamp(r, (w - r).max(r)),
        (point.y * h).clamp(r, (h - r).max(r)),
    )
}

/// The point under a press, nearest first.
fn point_at(
    gradient: &VideoGradient,
    selected: usize,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Option<usize> {
    gradient
        .stops
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let r = if index == selected {
                SELECTED_POINT_RADIUS
            } else {
                POINT_RADIUS
            };
            let (cx, cy) = point_center(point, w, h, r);
            (index, (x - cx).hypot(y - cy))
        })
        .filter(|(_, distance)| *distance <= POINT_GRAB_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// A colour as a pure colour washed toward white: `t` is the wash, 0 = the
/// pure colour, 1 = white. It is the exact inverse of `tint_mix`.
pub(crate) fn tint_split(color: (u8, u8, u8)) -> ((u8, u8, u8), f64) {
    let low = color.0.min(color.1).min(color.2);
    let t = f64::from(low) / 255.0;
    let (hue, _, value) = rgb_to_hsv(color.0, color.1, color.2);
    let base_value = if t < 1.0 {
        ((value - t) / (1.0 - t)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (hsv_to_rgb(hue, 1.0, base_value), t)
}

pub(crate) fn tint_mix(base: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let mix = |channel: u8| (f64::from(channel) * (1.0 - t) + 255.0 * t).round() as u8;
    (mix(base.0), mix(base.1), mix(base.2))
}

fn set_rgb(cr: &gtk4::cairo::Context, color: (u8, u8, u8)) {
    cr.set_source_rgb(
        f64::from(color.0) / 255.0,
        f64::from(color.1) / 255.0,
        f64::from(color.2) / 255.0,
    );
}

fn draw_points_plane(
    cr: &gtk4::cairo::Context,
    w: f64,
    h: f64,
    gradient: &VideoGradient,
    selected: usize,
    hovered: Option<Control>,
) {
    if w < 2.0 || h < 2.0 {
        return;
    }
    let _ = cr.save();
    rounded_rect(cr, 0.0, 0.0, w, h, FIELD_RADIUS);
    cr.clip();

    // The gradient itself, rendered small and scaled up: it is smooth, so a
    // third of the resolution is indistinguishable and far cheaper per frame.
    let (bw, bh) = ((w / 3.0).ceil().max(1.0), (h / 3.0).ceil().max(1.0));
    let surface = bitmap_to_surface(&render_gradient(gradient, bw as u32, bh as u32));
    let _ = cr.save();
    cr.scale(w / bw, h / bh);
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.source().set_filter(gtk4::cairo::Filter::Bilinear);
    cr.source().set_extend(gtk4::cairo::Extend::Pad);
    let _ = cr.paint();
    let _ = cr.restore();

    // Dimmed, so the points and controls read on any palette, and dotted.
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.36);
    let _ = cr.paint();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10);
    let mut gy = GRID_PITCH / 2.0;
    while gy < h {
        let mut gx = GRID_PITCH / 2.0;
        while gx < w {
            cr.arc(gx, gy, 0.7, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            gx += GRID_PITCH;
        }
        gy += GRID_PITCH;
    }
    let _ = cr.restore();

    let count = gradient.stops.len();
    for control in CONTROLS {
        draw_control(
            cr,
            control,
            w,
            h,
            control_enabled(control, count),
            hovered == Some(control),
        );
    }

    // The other points first, so the selected knob always sits on top.
    for (index, point) in gradient.stops.iter().enumerate() {
        if index == selected {
            continue;
        }
        let (cx, cy) = point_center(point, w, h, POINT_RADIUS);
        draw_handle_ring(cr, cx, cy, POINT_RADIUS);
        set_rgb(cr, (point.r, point.g, point.b));
        cr.arc(cx, cy, POINT_RADIUS - 2.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
    if let Some(point) = gradient.stops.get(selected) {
        let (cx, cy) = point_center(point, w, h, SELECTED_POINT_RADIUS);
        draw_handle_ring(cr, cx, cy, SELECTED_POINT_RADIUS);
        set_rgb(cr, (point.r, point.g, point.b));
        cr.arc(
            cx,
            cy,
            SELECTED_POINT_RADIUS - 3.0,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = cr.fill();
    }
}

fn draw_control(
    cr: &gtk4::cairo::Context,
    control: Control,
    w: f64,
    h: f64,
    enabled: bool,
    hovered: bool,
) {
    let (cx, cy) = control_center(control, w, h);
    if enabled && hovered {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
        rounded_rect(
            cr,
            cx - CONTROL_CHIP / 2.0,
            cy - CONTROL_CHIP / 2.0,
            CONTROL_CHIP,
            CONTROL_CHIP,
            7.0,
        );
        let _ = cr.fill();
    }
    cr.set_source_rgba(1.0, 1.0, 1.0, if enabled { 0.92 } else { 0.32 });
    cr.set_line_width(1.6);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    let arm = 5.0;
    match control {
        Control::Remove => {
            cr.move_to(cx - arm, cy);
            cr.line_to(cx + arm, cy);
        }
        Control::Add => {
            cr.move_to(cx - arm, cy);
            cr.line_to(cx + arm, cy);
            cr.move_to(cx, cy - arm);
            cr.line_to(cx, cy + arm);
        }
        Control::Shuffle => {
            // A curved arrow over the top, landing pointing down on the right.
            let (ax, ay, r) = (cx, cy + 1.5, 4.5);
            cr.arc(ax, ay, r, std::f64::consts::PI, std::f64::consts::TAU);
            let (tx, ty) = (ax + r, ay);
            cr.move_to(tx - 2.6, ty - 1.8);
            cr.line_to(tx, ty + 0.6);
            cr.line_to(tx + 2.4, ty - 2.0);
        }
    }
    let _ = cr.stroke();
}

/// The tint bar: the selected point's pure colour washing out to white.
fn draw_tint_bar(cr: &gtk4::cairo::Context, w: f64, h: f64, color: (u8, u8, u8)) {
    if w < 2.0 || h < 2.0 {
        return;
    }
    let (base, t) = tint_split(color);
    let bar_h = SPECTRUM_BAR_THICKNESS.min(h);
    let bar_y = (h - bar_h) / 2.0;
    let wash = gtk4::cairo::LinearGradient::new(HANDLE_RADIUS, 0.0, w - HANDLE_RADIUS, 0.0);
    wash.add_color_stop_rgb(
        0.0,
        f64::from(base.0) / 255.0,
        f64::from(base.1) / 255.0,
        f64::from(base.2) / 255.0,
    );
    wash.add_color_stop_rgb(1.0, 1.0, 1.0, 1.0);
    rounded_rect(cr, 0.0, bar_y, w, bar_h, bar_h / 2.0);
    let _ = cr.set_source(&wash);
    let _ = cr.fill();

    let r = HANDLE_RADIUS;
    let cx = spectrum_handle_x(t, w, r);
    let cy = h / 2.0;
    draw_handle_ring(cr, cx, cy, r);
    set_rgb(cr, color);
    cr.arc(cx, cy, (r - 2.5).max(1.0), 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

/// A soft, related palette: one random hue with its neighbours, light enough
/// to sit behind a screenshot.
pub(crate) fn shuffled_points(count: usize) -> Vec<GradientStop> {
    let random = |low: f64, high: f64| gtk4::glib::random_double_range(low, high);
    let base = random(0.0, 1.0);
    (0..count)
        .map(|index| {
            let spread = if index == 0 { 0.0 } else { random(0.04, 0.16) };
            let hue = (base + spread * if index % 2 == 0 { 1.0 } else { -1.0 }).rem_euclid(1.0);
            let (r, g, b) = hsv_to_rgb(hue, random(0.28, 0.72), random(0.82, 1.0));
            GradientStop::point(random(0.12, 0.88), random(0.12, 0.88), r, g, b)
        })
        .collect()
}

/// A deeper neighbour of `color`: a touch more saturated and a little darker,
/// so a gradient seeded from one colour still reads as a gradient.
pub(crate) fn companion_color(color: (u8, u8, u8)) -> (u8, u8, u8) {
    let (hue, saturation, value) = rgb_to_hsv(color.0, color.1, color.2);
    hsv_to_rgb(
        (hue - 0.03).rem_euclid(1.0),
        (saturation + 0.28).min(1.0),
        (value - 0.06).max(0.2),
    )
}

/// Where a new point goes: the spot on a coarse grid farthest from every
/// point already there.
pub(crate) fn free_spot(gradient: &VideoGradient) -> (f64, f64) {
    let mut best = (0.5, 0.5);
    let mut best_distance = -1.0;
    for gx in 0..5 {
        for gy in 0..5 {
            let (x, y) = (0.15 + f64::from(gx) * 0.175, 0.15 + f64::from(gy) * 0.175);
            let nearest = gradient
                .stops
                .iter()
                .map(|point| (point.position - x).hypot(point.y - y))
                .fold(f64::INFINITY, f64::min);
            if nearest > best_distance {
                best_distance = nearest;
                best = (x, y);
            }
        }
    }
    best
}

pub(super) fn build_point_gradient_page(
    fill: &FillOps,
    notify: &Rc<dyn Fn()>,
    sampler: &Rc<PreviewSampler>,
    on_drag: Rc<dyn Fn(bool)>,
) -> PointGradientPage {
    let widget = GtkBox::new(Orientation::Vertical, 0);
    widget.set_hexpand(true);

    let selected = Rc::new(Cell::new(0usize));
    let hovered: Rc<Cell<Option<Control>>> = Rc::new(Cell::new(None));

    // Every edit goes through here: read the points, change them, write them
    // back as the fill, and let the editor repaint.
    let commit: Rc<dyn Fn(&dyn Fn(&mut VideoGradient))> = {
        let fill = fill.clone();
        let notify = notify.clone();
        let selected = selected.clone();
        Rc::new(move |edit: &dyn Fn(&mut VideoGradient)| {
            let mut gradient = points_view(&fill);
            edit(&mut gradient);
            let gradient = gradient.normalized();
            selected.set(selected.get().min(gradient.stops.len().saturating_sub(1)));
            (fill.set_gradient)(gradient);
            notify();
        })
    };
    let selected_color = {
        let fill = fill.clone();
        let selected = selected.clone();
        move || {
            let gradient = points_view(&fill);
            let point = gradient.stops[selected.get().min(gradient.stops.len() - 1)];
            (point.r, point.g, point.b)
        }
    };
    let set_selected_color: Rc<dyn Fn((u8, u8, u8))> = {
        let commit = commit.clone();
        let selected = selected.clone();
        Rc::new(move |color: (u8, u8, u8)| {
            let index = selected.get();
            commit(&move |gradient: &mut VideoGradient| {
                if let Some(point) = gradient.stops.get_mut(index) {
                    (point.r, point.g, point.b) = color;
                }
            });
        })
    };

    // ── The plane: the gradient, its points, and the controls. ──
    let plane = DrawingArea::new();
    plane.add_css_class("recording-editor-custom-field");
    plane.set_content_height(PLANE_HEIGHT);
    plane.set_hexpand(true);
    plane.set_draw_func({
        let fill = fill.clone();
        let selected = selected.clone();
        let hovered = hovered.clone();
        move |_, cr, w, h| {
            let gradient = points_view(&fill);
            draw_points_plane(
                cr,
                f64::from(w),
                f64::from(h),
                &gradient,
                selected.get(),
                hovered.get(),
            );
        }
    });
    widget.append(&plane);

    let run_control = {
        let commit = commit.clone();
        let selected = selected.clone();
        let fill = fill.clone();
        move |control: Control| {
            let count = points_view(&fill).stops.len();
            if !control_enabled(control, count) {
                return;
            }
            match control {
                Control::Remove => {
                    let index = selected.get();
                    commit(&move |gradient: &mut VideoGradient| {
                        if index < gradient.stops.len() {
                            gradient.stops.remove(index);
                        }
                    });
                    selected.set(index.saturating_sub(1));
                }
                Control::Add => {
                    let index = selected.get();
                    commit(&move |gradient: &mut VideoGradient| {
                        let source = gradient.stops[index.min(gradient.stops.len() - 1)];
                        let (hue, saturation, value) = rgb_to_hsv(source.r, source.g, source.b);
                        let (r, g, b) =
                            hsv_to_rgb((hue + 0.09).rem_euclid(1.0), saturation.max(0.3), value);
                        let (x, y) = free_spot(gradient);
                        gradient.stops.push(GradientStop::point(x, y, r, g, b));
                    });
                    selected.set(count);
                }
                Control::Shuffle => {
                    let fresh = shuffled_points(count);
                    commit(&move |gradient: &mut VideoGradient| {
                        gradient.stops = fresh.clone();
                    });
                }
            }
        }
    };

    let local_repaint: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    attach_handle_drag(
        &plane,
        on_drag.clone(),
        {
            let fill = fill.clone();
            let selected = selected.clone();
            let local_repaint = local_repaint.clone();
            move |x, y, w, h| {
                if let Some(control) = control_at(x, y, w, h) {
                    run_control(control);
                    return None;
                }
                let gradient = points_view(&fill);
                let index = point_at(&gradient, selected.get(), x, y, w, h)?;
                selected.set(index);
                if let Some(repaint) = local_repaint.borrow().as_ref() {
                    repaint();
                }
                let point = &gradient.stops[index];
                Some(HandleDrag::grab((point.position * w, point.y * h)))
            }
        },
        {
            let commit = commit.clone();
            let selected = selected.clone();
            move |gesture, x, y| {
                let Some(widget) = gesture.widget() else {
                    return;
                };
                let (w, h) = drawn_size(&widget);
                let index = selected.get();
                commit(&move |gradient| {
                    if let Some(point) = gradient.stops.get_mut(index) {
                        point.position = (x / w).clamp(0.0, 1.0);
                        point.y = (y / h).clamp(0.0, 1.0);
                    }
                });
            }
        },
    );

    let motion = EventControllerMotion::new();
    motion.connect_motion({
        let hovered = hovered.clone();
        let plane = plane.clone();
        move |_, x, y| {
            let (w, h) = drawn_size(plane.upcast_ref());
            let over = control_at(x, y, w, h);
            if over != hovered.get() {
                hovered.set(over);
                plane.queue_draw();
            }
            let cursor = if over.is_some() { "pointer" } else { "default" };
            plane.set_cursor_from_name(Some(cursor));
        }
    });
    motion.connect_leave({
        let hovered = hovered.clone();
        let plane = plane.clone();
        move |_| {
            hovered.set(None);
            plane.queue_draw();
        }
    });
    plane.add_controller(motion);

    // ── The tint bar: the selected point's colour, washed toward white. ──
    let bar = DrawingArea::new();
    bar.add_css_class("recording-editor-custom-spectrum");
    bar.set_content_height(ui_px_i(SPECTRUM_CONTENT_HEIGHT));
    bar.set_hexpand(true);
    bar.set_draw_func({
        let selected_color = selected_color.clone();
        move |_, cr, w, h| draw_tint_bar(cr, f64::from(w), f64::from(h), selected_color())
    });
    // The pure colour is read once per drag: washed all the way to white, a
    // colour no longer remembers its hue.
    let drag_base: Rc<Cell<(u8, u8, u8)>> = Rc::new(Cell::new((255, 255, 255)));
    attach_handle_drag(
        &bar,
        on_drag,
        {
            let selected_color = selected_color.clone();
            let drag_base = drag_base.clone();
            move |x, _, w, _| {
                let (base, t) = tint_split(selected_color());
                drag_base.set(base);
                Some(rail_grab(x, t, w))
            }
        },
        {
            let set_selected_color = set_selected_color.clone();
            move |gesture, x, _| {
                let Some(widget) = gesture.widget() else {
                    return;
                };
                let w = drawn_size(&widget).0;
                set_selected_color(tint_mix(drag_base.get(), rail_value(x, w)));
            }
        },
    );
    widget.append(&bar);

    // ── The hex pill and the eyedropper. ──
    let bottom = GtkBox::new(Orientation::Horizontal, 8);
    bottom.add_css_class("recording-editor-custom-bottom-row");
    let value_row = GtkBox::new(Orientation::Horizontal, 0);
    value_row.add_css_class("recording-editor-custom-value-row");
    value_row.set_hexpand(true);
    let hex = Entry::new();
    hex.add_css_class("recording-editor-custom-hex");
    hex.set_has_frame(false);
    hex.set_width_chars(7);
    hex.set_max_width_chars(7);
    hex.set_hexpand(true);
    gtk4::prelude::EditableExt::set_alignment(&hex, 0.5);
    value_row.append(&hex);
    bottom.append(&value_row);
    let commit_hex = {
        let set_selected_color = set_selected_color.clone();
        let selected_color = selected_color.clone();
        move |entry: &Entry| match parse_hex(&entry.text()) {
            Some(color) if color != selected_color() => set_selected_color(color),
            Some(_) => {}
            None => entry.set_text(&hex_string(selected_color())),
        }
    };
    hex.connect_activate({
        let commit_hex = commit_hex.clone();
        move |entry| commit_hex(entry)
    });
    let focus = EventControllerFocus::new();
    focus.connect_leave({
        let hex = hex.clone();
        move |_| commit_hex(&hex)
    });
    hex.add_controller(focus);

    // The hex pill follows the selected point. The periodic refresh leaves a
    // focused entry alone, but a selection or a preview pick must replace it
    // at once or the field would still show the previous point's colour.
    let set_hex_text: Rc<dyn Fn((u8, u8, u8), bool)> = {
        let hex = hex.clone();
        Rc::new(move |color, force| {
            let text = hex_string(color);
            if force || (!hex.has_focus() && hex.text().as_str() != text.as_str()) {
                hex.set_text(&text);
            }
        })
    };
    let redraw_selection: Rc<dyn Fn()> = {
        let plane = plane.clone();
        let bar = bar.clone();
        let selected_color = selected_color.clone();
        let set_hex_text = set_hex_text.clone();
        Rc::new(move || {
            plane.queue_draw();
            bar.queue_draw();
            set_hex_text(selected_color(), true);
        })
    };
    *local_repaint.borrow_mut() = Some(redraw_selection);
    bottom.append(&eyedropper_button({
        let set_selected_color = set_selected_color.clone();
        let set_hex_text = set_hex_text.clone();
        let sampler = sampler.clone();
        move || {
            let set_selected_color = set_selected_color.clone();
            let set_hex_text = set_hex_text.clone();
            sampler.arm(
                PickerSlot::Gradient,
                Rc::new(move |color| {
                    set_selected_color(color);
                    set_hex_text(color, true);
                }),
            );
        }
    }));
    widget.append(&bottom);

    let repaint: Rc<dyn Fn()> = {
        let plane = plane.clone();
        let bar = bar.clone();
        let selected_color = selected_color.clone();
        let set_hex_text = set_hex_text.clone();
        Rc::new(move || {
            plane.queue_draw();
            bar.queue_draw();
            set_hex_text(selected_color(), false);
        })
    };
    // Picking the Gradient tab makes the fill a gradient at once. A fill that
    // is not a points gradient yet starts from the colour on the Color page
    // and a deeper companion of it, so the background changes gently.
    let activate: Rc<dyn Fn()> = {
        let fill = fill.clone();
        let selected = selected.clone();
        Rc::new(move || {
            if (fill.get_gradient)().kind == GradientKind::Points {
                commit(&|_: &mut VideoGradient| {});
                return;
            }
            let color = (fill.get_color)();
            let companion = companion_color(color);
            selected.set(0);
            commit(&move |gradient: &mut VideoGradient| {
                gradient.stops = vec![
                    GradientStop::point(0.62, 0.3, color.0, color.1, color.2),
                    GradientStop::point(0.82, 0.32, companion.0, companion.1, companion.2),
                ];
            });
        })
    };

    PointGradientPage {
        widget,
        repaint,
        activate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_drag_commits_its_latest_coordinate_on_release() {
        let mut drag = HandleDrag::grab((70.0, 30.0));
        assert_eq!(drag.position((0.0, 0.0)), None);
        assert_eq!(drag.position((4.0, 2.0)), Some((74.0, 32.0)));
        // The release offset is total movement, not an extra delta.
        assert_eq!(drag.position((7.0, 6.0)), Some((77.0, 36.0)));
        assert_eq!(drag.position((7.0, 6.0)), None);
    }

    #[test]
    fn grabbing_either_rail_keeps_the_pickup_offset() {
        for value in [0.0, 0.25, 0.85, 1.0] {
            let center = spectrum_handle_x(value, 192.0, HANDLE_RADIUS);
            let mut drag = rail_grab(center + 3.0, value, 192.0);
            assert_eq!(drag.position((0.0, 0.0)), None);
            let (x, _) = drag.position((-3.0, 0.0)).unwrap();
            assert_eq!(x, center - 3.0);
            assert!((rail_value(center, 192.0) - value).abs() < 1e-9);
        }
        let mut click = rail_grab(80.0, 0.0, 192.0);
        assert_eq!(click.position((0.0, 0.0)), Some((80.0, 0.0)));
    }

    #[test]
    fn the_tint_wash_round_trips() {
        for color in [
            (255, 188, 70),
            (247, 236, 232),
            (199, 0, 146),
            (40, 90, 200),
        ] {
            let (base, t) = tint_split(color);
            let back = tint_mix(base, t);
            let close = |a: u8, b: u8| (i32::from(a) - i32::from(b)).abs() <= 2;
            assert!(
                close(back.0, color.0) && close(back.1, color.1) && close(back.2, color.2),
                "{color:?} came back as {back:?}"
            );
        }
    }

    #[test]
    fn the_controls_follow_the_point_bounds() {
        assert!(
            !control_enabled(Control::Remove, 2),
            "two points is the floor"
        );
        assert!(control_enabled(Control::Add, 2));
        assert!(control_enabled(Control::Remove, 3));
        assert!(
            !control_enabled(Control::Add, 3),
            "three points is the ceiling"
        );
    }

    #[test]
    fn a_press_on_a_control_is_not_a_press_on_a_point() {
        let (w, h) = (200.0, 150.0);
        for control in CONTROLS {
            let (x, y) = control_center(control, w, h);
            assert_eq!(control_at(x, y, w, h), Some(control));
        }
        assert_eq!(control_at(w / 2.0, 20.0, w, h), None);
    }

    #[test]
    fn a_new_point_lands_away_from_the_others() {
        let gradient = VideoGradient {
            kind: GradientKind::Points,
            stops: vec![
                GradientStop::point(0.2, 0.2, 255, 0, 0),
                GradientStop::point(0.8, 0.8, 0, 0, 255),
            ],
            angle_degrees: 0.0,
            reversed: false,
        };
        let (x, y) = free_spot(&gradient);
        for point in &gradient.stops {
            assert!((point.position - x).hypot(point.y - y) > 0.3);
        }
    }
}
