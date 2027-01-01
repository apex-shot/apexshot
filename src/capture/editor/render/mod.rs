use super::color::{highlighter_stroke_width, HIGHLIGHTER_ALPHA_SCALE};
use super::numbering_style::{NumberSize, NumberingStyle};
use super::types::{
    AnnotationAction, DrawColor, FrameStyle, Point, Rect, SelectHandle, ViewTransform,
};
use image::{ImageBuffer, RgbaImage};
use rayon::prelude::*;

mod arrows;
mod background_blur;
mod effects;
mod frame_band;
mod liquid_glass;
mod noise;
pub(crate) mod scene_shadow;
mod text;

pub(crate) use arrows::arrow_handle_centres;
pub use arrows::{
    arrow_geometry, arrow_line_width, arrow_min_length, draw_arrow, draw_arrow_control_handles,
    draw_arrow_selection_outline,
};
pub use background_blur::{
    apply_background_blur, blur_background_surface, BACKGROUND_BLUR_MAX_RADIUS,
};
pub(crate) use effects::flatten_pixel_over_white;
pub use effects::{
    apply_blackout_rect, apply_blur_rect, apply_censor_rect, apply_focus_rect, apply_hybrid_blur,
    hybrid_blur_radius_passes,
};
pub use frame_band::bake_frame_band;
pub use noise::{apply_background_noise, paint_background_noise};
#[allow(unused_imports)]
pub use text::{
    cursor_position_for_text_point, draw_active_text_input, draw_pointer_handle,
    draw_preedit_underline, draw_text, draw_text_caret, draw_text_chrome, draw_text_edit_border,
    draw_text_edit_handles, draw_wrapped_text, layout_wrapped_text, measure_text_width,
    text_action_bounds, text_handles, text_ink, text_padding, BoxF, TextBlock, TextHandle,
    TextLayout, TextLayoutLine,
};

pub fn draw_rgba_to_context(context: &cairo::Context, image: &RgbaImage) {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return;
    }

    let stride = match cairo::Format::ARgb32.stride_for_width(width) {
        Ok(v) => v,
        Err(_) => return,
    };

    let data = rgba_to_cairo_argb_bytes(image);
    let surface = match cairo::ImageSurface::create_for_data(
        data,
        cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    ) {
        Ok(s) => s,
        Err(_) => return,
    };

    paint_surface_with_filter(context, &surface, 0.0, 0.0, cairo::Filter::Nearest);
}

/// Clip vector annotations and drafts to the visible screenshot/background canvas.
pub fn clip_annotation_content_to_canvas(context: &cairo::Context, transform: ViewTransform) {
    let (min_x, min_y, max_x, max_y) = transform.canvas_bounds_in_image_coords();
    context.rectangle(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    );
    context.clip();
}
pub fn rgba_image_to_surface(image: &RgbaImage) -> Option<cairo::ImageSurface> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }

    let stride = cairo::Format::ARgb32.stride_for_width(width).ok()?;
    let data = rgba_to_cairo_argb_bytes(image);

    cairo::ImageSurface::create_for_data(
        data,
        cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .ok()
}
pub fn paint_surface_with_filter(
    context: &cairo::Context,
    surface: &cairo::ImageSurface,
    x: f64,
    y: f64,
    filter: cairo::Filter,
) {
    if context.set_source_surface(surface, x, y).is_ok() {
        let source = context.source();
        source.set_filter(filter);
        let _ = context.paint();
    }
}
pub fn editor_image_filter_for_scale(_scale: f64) -> cairo::Filter {
    cairo::Filter::Good
}

/// Filter for interactive frames (drags, drafts).
///
/// A pointer-driven repaint cannot afford the quality resample — `Good` costs tens
/// of milliseconds per frame on a screenshot-sized surface, which is what made
/// dragging feel laggy. Interactive frames trade a little resample quality for a
/// cheap frame; the resting repaint still uses [`editor_image_filter_for_scale`],
/// so nothing stays soft once the pointer is released.
pub fn editor_interactive_image_filter() -> cairo::Filter {
    cairo::Filter::Bilinear
}
pub fn draw_annotation_action(context: &cairo::Context, action: &AnnotationAction) {
    match action {
        AnnotationAction::Pen {
            points,
            color,
            stroke_size,
        } => draw_pen(context, points, *color, *stroke_size),
        AnnotationAction::Highlighter {
            points,
            color,
            stroke_size,
        } => draw_highlighter(context, points, *color, *stroke_size),
        AnnotationAction::Circle {
            rect,
            color,
            stroke_size,
            shadow,
        } => draw_circle_with_shadow(context, *rect, *color, *stroke_size, *shadow),
        AnnotationAction::Line {
            start,
            end,
            color,
            stroke_size,
            shadow,
        } => draw_line_with_shadow(context, *start, *end, *color, *stroke_size, *shadow),
        AnnotationAction::Arrow {
            start,
            end,
            color,
            stroke_size,
            style,
            control_points,
            shadow,
            ..
        } => draw_arrow(
            context,
            *start,
            *end,
            *color,
            *stroke_size,
            *style,
            control_points.clone(),
            *shadow,
        ),
        AnnotationAction::Box {
            rect,
            color,
            stroke_size,
            shadow,
        } => draw_box_with_shadow(context, *rect, *color, *stroke_size, *shadow),
        AnnotationAction::Text {
            color,
            shadow,
            background_color,
            ..
        } => {
            if let Some(block) = TextBlock::of(action) {
                block.draw(context, *color, *shadow, *background_color);
            }
        }
        AnnotationAction::Number {
            position,
            number,
            color,
            style,
            size,
            marker_scale,
            shadow,
            tail,
        } => draw_number_with_shadow(
            context,
            *position,
            *number,
            *color,
            *style,
            *size,
            *marker_scale,
            *shadow,
            *tail,
        ),
        AnnotationAction::Obfuscate { .. } => {}
        AnnotationAction::Focus { .. } => {}
    }
}
pub fn draw_draft_action(context: &cairo::Context, action: &AnnotationAction) {
    match action {
        AnnotationAction::Pen {
            points,
            color,
            stroke_size,
        } => {
            // Full opacity while drafting so release matches the live preview.
            draw_pen(context, points, *color, *stroke_size);
        }
        AnnotationAction::Highlighter {
            points,
            color,
            stroke_size,
        } => {
            draw_highlighter(context, points, *color, *stroke_size);
        }
        AnnotationAction::Circle {
            rect,
            color,
            stroke_size,
            shadow,
        } => {
            draw_circle_with_shadow(context, *rect, *color, *stroke_size, *shadow);
        }
        AnnotationAction::Line {
            start,
            end,
            color,
            stroke_size,
            shadow,
        } => {
            // Full opacity while drafting so release matches the live preview.
            draw_line_with_shadow(context, *start, *end, *color, *stroke_size, *shadow);
        }
        AnnotationAction::Arrow {
            start,
            end,
            color,
            stroke_size,
            style,
            control_points,
            shadow,
            ..
        } => {
            draw_arrow(
                context,
                *start,
                *end,
                *color,
                *stroke_size,
                *style,
                control_points.clone(),
                *shadow,
            );
        }
        AnnotationAction::Box {
            rect,
            color,
            stroke_size,
            shadow,
        } => {
            draw_box_with_shadow(context, *rect, *color, *stroke_size, *shadow);
        }
        AnnotationAction::Text {
            color,
            shadow,
            background_color,
            ..
        } => {
            if let Some(block) = TextBlock::of(action) {
                block.draw(context, *color, *shadow, *background_color);
            }
        }
        AnnotationAction::Number {
            position,
            number,
            color,
            style,
            size,
            marker_scale,
            shadow,
            tail,
        } => {
            draw_number_with_shadow(
                context,
                *position,
                *number,
                color.with_alpha(0.88),
                *style,
                *size,
                *marker_scale,
                *shadow,
                *tail,
            );
        }
        AnnotationAction::Obfuscate { rect, .. } | AnnotationAction::Focus { rect, .. } => {
            draw_effect_draft_rect(context, *rect);
        }
    }
}

fn draw_effect_draft_rect(context: &cairo::Context, rect: Rect) {
    context.set_source_rgba(0.18, 0.48, 0.94, 0.18);
    context.rectangle(
        rect.x as f64,
        rect.y as f64,
        rect.width as f64,
        rect.height as f64,
    );
    let _ = context.fill_preserve();
    context.set_source_rgba(0.20, 0.56, 0.98, 0.95);
    context.set_line_width(2.0);
    let _ = context.stroke();
}
#[allow(dead_code)]
/// Paint the crop mask, thirds guides, and resize handles in image space.
pub fn draw_crop_overlay(
    context: &cairo::Context,
    image_width: f64,
    image_height: f64,
    rect: Rect,
    active: bool,
    view_scale: f64,
) {
    draw_mapped_crop_overlay(
        context,
        image_width,
        image_height,
        rect,
        active,
        view_scale,
        |p| p,
    );
}

/// Map the source-pixel crop through the same camera as the screenshot.
/// Only the guide positions change; the handle sizes stay in screen pixels.
pub(crate) fn draw_mapped_crop_overlay(
    context: &cairo::Context,
    image_width: f64,
    image_height: f64,
    rect: Rect,
    active: bool,
    view_scale: f64,
    project: impl Fn(Point) -> Point,
) {
    let x = rect.x as f64;
    let y = rect.y as f64;
    let width = rect.width as f64;
    let height = rect.height as f64;

    if width <= 1.0 || height <= 1.0 {
        return;
    }

    let outline = |x: f64, y: f64, w: f64, h: f64| {
        let p = project(Point { x, y });
        context.move_to(p.x, p.y);
        for (x, y) in [(x + w, y), (x + w, y + h), (x, y + h)] {
            let p = project(Point { x, y });
            context.line_to(p.x, p.y);
        }
        context.close_path();
    };
    let _ = context.save();
    context.set_operator(cairo::Operator::Over);
    context.new_path();
    outline(0.0, 0.0, image_width, image_height);
    outline(x, y, width, height);
    context.set_fill_rule(cairo::FillRule::EvenOdd);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.48);
    let _ = context.fill();
    outline(x, y, width, height);
    let scale = view_scale.max(0.0001);
    context.set_line_width(3.0 / scale);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.80);
    let _ = context.stroke_preserve();
    context.set_line_width(1.0 / scale);
    context.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    let _ = context.stroke();

    let mid_x = x + width / 2.0;
    let mid_y = y + height / 2.0;
    for idx in 1..=2 {
        let dx = width * (idx as f64) / 3.0;
        let dy = height * (idx as f64) / 3.0;

        for ((ax, ay), (bx, by)) in [
            ((x + dx, y), (x + dx, y + height)),
            ((x, y + dy), (x + width, y + dy)),
        ] {
            let a = project(Point { x: ax, y: ay });
            let b = project(Point { x: bx, y: by });
            context.move_to(a.x, a.y);
            context.line_to(b.x, b.y);
        }
    }
    context.set_source_rgba(0.0, 0.0, 0.0, 0.38);
    context.set_line_width(2.0 / scale);
    let _ = context.stroke_preserve();
    context.set_source_rgba(1.0, 1.0, 1.0, 0.72);
    context.set_line_width(1.0 / scale);
    let _ = context.stroke();

    let handle = 12.0 / scale;
    for (hx, hy) in [
        (x, y),
        (mid_x, y),
        (x + width, y),
        (x, mid_y),
        (x + width, mid_y),
        (x, y + height),
        (mid_x, y + height),
        (x + width, y + height),
    ] {
        let p = project(Point { x: hx, y: hy });
        context.rectangle(p.x - handle / 2.0, p.y - handle / 2.0, handle, handle);
        context.set_source_rgba(0.08, 0.08, 0.09, 0.9);
        let _ = context.fill_preserve();
        context.set_source_rgba(0.0, 0.0, 0.0, 0.85);
        context.set_line_width(3.0 / scale);
        let _ = context.stroke_preserve();
        context.set_source_rgba(1.0, 1.0, 1.0, if active { 1.0 } else { 0.85 });
        context.set_line_width(1.2 / scale);
        let _ = context.stroke();
    }
    let _ = context.restore();
}
pub(super) fn selection_outline_stroke_width(view_scale: f64) -> f64 {
    TEXT_EDIT_BORDER_WIDTH / view_scale.max(0.01)
}
pub fn draw_selection_outline(context: &cairo::Context, rect: Rect, view_scale: f64) {
    let scale = view_scale.max(0.01);
    let width = rect.width.max(1) as f64;
    let height = rect.height.max(1) as f64;
    let x = rect.x as f64;
    let y = rect.y as f64;

    let _ = context.save();

    // Solid blue rounded-rect border — same style as the text edit border.
    let radius = (4.0 / scale).min(width / 2.0).min(height / 2.0);
    context.set_source_rgba(
        TEXT_EDIT_BORDER_COLOR.0,
        TEXT_EDIT_BORDER_COLOR.1,
        TEXT_EDIT_BORDER_COLOR.2,
        1.0,
    );
    context.set_line_width(selection_outline_stroke_width(scale));
    context.set_dash(&[], 0.0);

    context.new_path();
    context.move_to(x + radius, y);
    context.line_to(x + width - radius, y);
    context.arc(
        x + width - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    context.line_to(x + width, y + height - radius);
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    context.line_to(x + radius, y + height);
    context.arc(
        x + radius,
        y + height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    context.line_to(x, y + radius);
    context.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        -std::f64::consts::FRAC_PI_2,
    );
    context.close_path();
    let _ = context.stroke();

    let _ = context.restore();
}
pub fn draw_selection_handles(
    context: &cairo::Context,
    handles: &[(SelectHandle, Point)],
    active_handle: Option<SelectHandle>,
    view_scale: f64,
) {
    if handles.is_empty() {
        return;
    }

    let scale = view_scale.max(0.01);

    let _ = context.save();
    for (handle, center) in handles {
        let is_active = active_handle.is_some_and(|active| active == *handle);
        let radius = (MOVE_HANDLE_RADIUS + if is_active { 1.0 } else { 0.0 }) / scale;

        // White outline ring. `arc()` line-to's the current point, so drop any
        // leftover path (e.g. a number label's `show_text`) first.
        context.new_path();
        context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        context.set_line_width(MOVE_HANDLE_OUTLINE_WIDTH / scale);
        context.arc(center.x, center.y, radius, 0.0, std::f64::consts::TAU);
        let _ = context.stroke();

        // Blue filled circle
        context.set_source_rgba(
            TEXT_EDIT_BORDER_COLOR.0,
            TEXT_EDIT_BORDER_COLOR.1,
            TEXT_EDIT_BORDER_COLOR.2,
            1.0,
        );
        context.arc(
            center.x,
            center.y,
            (radius - MOVE_HANDLE_OUTLINE_WIDTH / scale).max(1.0 / scale),
            0.0,
            std::f64::consts::TAU,
        );
        let _ = context.fill();
    }
    let _ = context.restore();
}
pub(super) const TEXT_EDIT_BORDER_COLOR: (f64, f64, f64) = (0.231, 0.510, 0.965); // #3b82f6
pub(super) const TEXT_EDIT_BORDER_WIDTH: f64 = 2.0;
pub(super) const TEXT_EDIT_BORDER_RADIUS: f64 = 4.0;
pub(super) const MOVE_HANDLE_RADIUS: f64 = 7.0;
pub(super) const MOVE_HANDLE_OUTLINE_WIDTH: f64 = 2.0;
pub(super) const RESIZE_HANDLE_SIZE: f64 = 10.0;
/// Build a smooth freehand path from sampled pointer points.
///
/// Uses midpoint quadratic segments (expressed as cubics for Cairo) so the
/// stroke follows the hand without the faceted look of raw polylines, while
/// still hitting the first and last sample exactly.
fn append_smoothed_stroke_path(context: &cairo::Context, points: &[Point]) {
    if points.is_empty() {
        return;
    }
    if points.len() == 1 {
        context.move_to(points[0].x, points[0].y);
        return;
    }
    if points.len() == 2 {
        context.move_to(points[0].x, points[0].y);
        context.line_to(points[1].x, points[1].y);
        return;
    }

    context.move_to(points[0].x, points[0].y);

    // Midpoint smoothing: each sample is a quadratic control point between
    // consecutive segment midpoints. Convert Q(P, C, M) → cubic for Cairo.
    let mut i = 1usize;
    while i < points.len() - 1 {
        let control = points[i];
        let end = Point {
            x: (points[i].x + points[i + 1].x) * 0.5,
            y: (points[i].y + points[i + 1].y) * 0.5,
        };
        // Current point is the cubic start (implicit).
        // C1 = P0 + 2/3 (C - P0), C2 = End + 2/3 (C - End)
        // Cairo curve_to uses absolute coordinates for both controls and end.
        // We approximate the quadratic with a degenerate cubic (both controls
        // at the sample) which is stable and looks natural for ink strokes.
        context.curve_to(control.x, control.y, control.x, control.y, end.x, end.y);
        i += 1;
    }

    let last = points[points.len() - 1];
    let prev = points[points.len() - 2];
    context.curve_to(prev.x, prev.y, prev.x, prev.y, last.x, last.y);
}
pub fn draw_pen(context: &cairo::Context, points: &[Point], color: DrawColor, stroke_size: f64) {
    if points.len() < 2 {
        return;
    }

    let stroke = stroke_size.max(0.5);
    let _ = context.save();
    context.set_antialias(cairo::Antialias::Best);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    context.set_line_width(stroke);
    context.set_line_cap(cairo::LineCap::Round);
    context.set_line_join(cairo::LineJoin::Round);
    append_smoothed_stroke_path(context, points);
    let _ = context.stroke();
    let _ = context.restore();
}
pub fn draw_highlighter(
    context: &cairo::Context,
    points: &[Point],
    color: DrawColor,
    stroke_size: f64,
) {
    if points.len() < 2 {
        return;
    }

    let stroke = highlighter_stroke_width(stroke_size);
    let _ = context.save();
    context.set_antialias(cairo::Antialias::Best);
    context.set_operator(cairo::Operator::Multiply);
    context.set_source_rgba(
        color.r,
        color.g,
        color.b,
        (color.a * HIGHLIGHTER_ALPHA_SCALE).clamp(0.05, 0.95),
    );
    context.set_line_width(stroke);
    context.set_line_cap(cairo::LineCap::Round);
    context.set_line_join(cairo::LineJoin::Round);
    append_smoothed_stroke_path(context, points);
    let _ = context.stroke();
    let _ = context.restore();
}
fn shadow_color_for(color: DrawColor) -> DrawColor {
    DrawColor::new(0.0, 0.0, 0.0, (color.a * 0.35).clamp(0.12, 0.35))
}
pub(super) fn draw_shadow_layer(
    context: &cairo::Context,
    shadow: bool,
    color: DrawColor,
    draw: impl Fn(&cairo::Context, DrawColor),
) {
    if shadow {
        let _ = context.save();
        context.translate(3.0, 3.0);
        draw(context, shadow_color_for(color));
        let _ = context.restore();
    }

    draw(context, color);
}
pub fn draw_circle(context: &cairo::Context, rect: Rect, color: DrawColor, stroke_size: f64) {
    let width = rect.width as f64;
    let height = rect.height as f64;
    if width <= 1.0 || height <= 1.0 {
        return;
    }

    let center_x = rect.x as f64 + width / 2.0;
    let center_y = rect.y as f64 + height / 2.0;
    let radius_x = width / 2.0;
    let radius_y = height / 2.0;
    let min_radius = radius_x.min(radius_y);

    let _ = context.save();
    context.set_antialias(cairo::Antialias::Best);
    context.set_source_rgba(color.r, color.g, color.b, color.a);

    // When one dimension is much smaller than the stroke size, the
    // scale-based ellipse rendering breaks — the stroke becomes
    // distorted into a line.  Use a rounded-rect path instead, which
    // degrades gracefully to a capsule/stadium shape for thin ellipses.
    if min_radius < stroke_size * 0.75 {
        let r = min_radius.max(0.5);
        let left = rect.x as f64 + r;
        let right = rect.x as f64 + width - r;
        let top = rect.y as f64 + r;
        let bottom = rect.y as f64 + height - r;
        context.set_line_width(stroke_size.max(0.5));
        context.new_sub_path();
        context.arc(
            left,
            top,
            r,
            std::f64::consts::PI,
            1.5 * std::f64::consts::PI,
        );
        context.arc(
            right,
            top,
            r,
            1.5 * std::f64::consts::PI,
            2.0 * std::f64::consts::PI,
        );
        context.arc(right, bottom, r, 0.0, 0.5 * std::f64::consts::PI);
        context.arc(
            left,
            bottom,
            r,
            0.5 * std::f64::consts::PI,
            std::f64::consts::PI,
        );
        context.close_path();
        let _ = context.stroke();
    } else {
        // Normal ellipse rendering for well-proportioned circles/ellipses
        context.translate(center_x, center_y);
        context.scale(radius_x, radius_y);
        context.set_line_width(stroke_size.max(0.5) / min_radius);
        context.new_sub_path();
        context.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
        let _ = context.stroke();
    }

    let _ = context.restore();
}
fn draw_circle_with_shadow(
    context: &cairo::Context,
    rect: Rect,
    color: DrawColor,
    stroke_size: f64,
    shadow: bool,
) {
    draw_shadow_layer(context, shadow, color, |ctx, draw_color| {
        draw_circle(ctx, rect, draw_color, stroke_size);
    });
}
pub fn draw_line(
    context: &cairo::Context,
    start: Point,
    end: Point,
    color: DrawColor,
    stroke_size: f64,
) {
    let _ = context.save();
    context.set_antialias(cairo::Antialias::Best);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    context.set_line_width(stroke_size.max(0.5));
    context.set_line_cap(cairo::LineCap::Round);
    context.set_line_join(cairo::LineJoin::Round);
    context.move_to(start.x, start.y);
    context.line_to(end.x, end.y);
    let _ = context.stroke();
    let _ = context.restore();
}
fn draw_line_with_shadow(
    context: &cairo::Context,
    start: Point,
    end: Point,
    color: DrawColor,
    stroke_size: f64,
    shadow: bool,
) {
    draw_shadow_layer(context, shadow, color, |ctx, draw_color| {
        draw_line(ctx, start, end, draw_color, stroke_size);
    });
}
pub fn draw_box(context: &cairo::Context, rect: Rect, color: DrawColor, stroke_size: f64) {
    let _ = context.save();
    context.set_antialias(cairo::Antialias::Best);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    context.set_line_width(stroke_size.max(0.5));
    context.set_line_cap(cairo::LineCap::Round);
    context.set_line_join(cairo::LineJoin::Round);
    context.rectangle(
        rect.x as f64,
        rect.y as f64,
        rect.width as f64,
        rect.height as f64,
    );
    let _ = context.stroke();
    let _ = context.restore();
}
fn draw_box_with_shadow(
    context: &cairo::Context,
    rect: Rect,
    color: DrawColor,
    stroke_size: f64,
    shadow: bool,
) {
    draw_shadow_layer(context, shadow, color, |ctx, draw_color| {
        draw_box(ctx, rect, draw_color, stroke_size);
    });
}
pub fn draw_number(
    context: &cairo::Context,
    position: Point,
    number: u32,
    color: DrawColor,
    style: NumberingStyle,
    size: NumberSize,
) {
    draw_marker(context, position, number, color, style, size, None);
}

/// The marker's outline: a circle, drawn out to `tip` when it has one.
fn marker_path(context: &cairo::Context, centre: Point, radius: f64, tip: Option<Point>) {
    context.new_path();
    let reach = tip.map_or(0.0, |tip| (tip.x - centre.x).hypot(tip.y - centre.y));
    let Some(tip) = tip.filter(|_| reach > radius * 1.12) else {
        context.arc(centre.x, centre.y, radius, 0.0, std::f64::consts::TAU);
        return;
    };
    let angle = (tip.y - centre.y).atan2(tip.x - centre.x);
    // A short pointer makes a drop; a long one narrows to a wedge.
    let spread = (45.0 * 1.5 * radius / reach).clamp(36.0, 48.0).to_radians();
    context.arc(
        centre.x,
        centre.y,
        radius,
        angle + spread,
        angle - spread + std::f64::consts::TAU,
    );
    let side = |at: f64| Point {
        x: centre.x + radius * at.cos(),
        y: centre.y + radius * at.sin(),
    };
    let near = |from: Point| {
        let (dx, dy) = (from.x - tip.x, from.y - tip.y);
        let t = (radius * 0.18 / dx.hypot(dy).max(0.001)).min(0.5);
        Point {
            x: tip.x + dx * t,
            y: tip.y + dy * t,
        }
    };
    let (before, after) = (near(side(angle - spread)), near(side(angle + spread)));
    context.line_to(before.x, before.y);
    context.curve_to(tip.x, tip.y, tip.x, tip.y, after.x, after.y);
    context.close_path();
}

fn draw_marker(
    context: &cairo::Context,
    position: Point,
    number: u32,
    color: DrawColor,
    style: NumberingStyle,
    size: NumberSize,
    tip: Option<Point>,
) {
    // Clear any existing path to prevent connecting lines between numbers
    context.new_path();

    let radius = size.radius();
    let font_size = size.font_size();

    // Draw the filled marker
    marker_path(context, position, radius, tip);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    let _ = context.fill();

    // Draw border as a new path
    marker_path(context, position, radius, tip);
    context.set_source_rgba(0.02, 0.03, 0.05, 0.42);
    context.set_line_width(1.5);
    let _ = context.stroke();

    // Calculate text color based on background luminance
    let luminance = (0.299 * color.r) + (0.587 * color.g) + (0.114 * color.b);
    let (text_r, text_g, text_b) = if luminance > 0.65 {
        (0.07, 0.08, 0.10)
    } else {
        (0.98, 0.99, 1.0)
    };

    // Format number according to style
    let label = style.format(number);

    // Draw text
    context.new_path();
    context.set_source_rgba(text_r, text_g, text_b, 0.98);
    context.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    context.set_font_size(font_size);

    if let Ok(extents) = context.text_extents(&label) {
        let text_x = position.x - (extents.width() / 2.0 + extents.x_bearing());
        let text_y = position.y - (extents.height() / 2.0 + extents.y_bearing());
        context.move_to(text_x, text_y);
    } else {
        context.move_to(position.x - 4.0, position.y + 4.0);
    }

    let _ = context.show_text(&label);
    context.new_path();
}
#[allow(clippy::too_many_arguments)]
fn draw_number_with_shadow(
    context: &cairo::Context,
    position: Point,
    number: u32,
    color: DrawColor,
    style: NumberingStyle,
    size: NumberSize,
    marker_scale: f64,
    shadow: bool,
    tail: Option<Point>,
) {
    let _ = context.save();
    context.translate(position.x, position.y);
    context.scale(marker_scale, marker_scale);
    // The marker is drawn about the origin in its own units.
    let tip = tail.map(|tail| Point {
        x: (tail.x - position.x) / marker_scale.max(0.001),
        y: (tail.y - position.y) / marker_scale.max(0.001),
    });
    draw_shadow_layer(context, shadow, color, |ctx, draw_color| {
        draw_marker(
            ctx,
            Point { x: 0.0, y: 0.0 },
            number,
            draw_color,
            style,
            size,
            tip,
        );
    });
    let _ = context.restore();
}
pub fn draw_canvas_checkerboard_background(
    context: &cairo::Context,
    width: i32,
    height: i32,
    tint: Option<DrawColor>,
    light: bool,
) {
    fn blend_channel(base: f64, overlay: f64, alpha: f64) -> f64 {
        base * (1.0 - alpha) + overlay * alpha
    }

    let tile_size = 14.0;
    let width = width.max(1) as f64;
    let height = height.max(1) as f64;

    let (base_dark, tile_dark) = if light {
        ((0.965, 0.969, 0.984), (0.941, 0.945, 0.961))
    } else {
        ((0.078, 0.078, 0.078), (0.114, 0.114, 0.114))
    };
    let (base_r, base_g, base_b, tile_r, tile_g, tile_b) = if let Some(color) = tint {
        let alpha = color.a.clamp(0.0, 1.0);
        (
            blend_channel(base_dark.0, color.r, alpha),
            blend_channel(base_dark.1, color.g, alpha),
            blend_channel(base_dark.2, color.b, alpha),
            blend_channel(tile_dark.0, color.r, alpha),
            blend_channel(tile_dark.1, color.g, alpha),
            blend_channel(tile_dark.2, color.b, alpha),
        )
    } else {
        (
            base_dark.0,
            base_dark.1,
            base_dark.2,
            tile_dark.0,
            tile_dark.1,
            tile_dark.2,
        )
    };

    // Use a pattern fill for the checkerboard instead of a loop of rectangles.
    // This is much more efficient, especially for large areas.
    let surface = cairo::ImageSurface::create(
        cairo::Format::Rgb24,
        (tile_size * 2.0) as i32,
        (tile_size * 2.0) as i32,
    )
    .expect("failed to create checkerboard surface");
    let pattern_ctx = cairo::Context::new(&surface).expect("failed to create pattern context");

    // Fill background
    pattern_ctx.set_source_rgb(base_r, base_g, base_b);
    pattern_ctx
        .paint()
        .expect("failed to paint pattern background");

    // Draw two tiles
    pattern_ctx.set_source_rgb(tile_r, tile_g, tile_b);
    pattern_ctx.rectangle(0.0, 0.0, tile_size, tile_size);
    pattern_ctx.rectangle(tile_size, tile_size, tile_size, tile_size);
    pattern_ctx.fill().expect("failed to fill pattern tiles");

    let pattern = cairo::SurfacePattern::create(&surface);
    pattern.set_extend(cairo::Extend::Repeat);

    context
        .set_source(&pattern)
        .expect("failed to set checkerboard pattern");
    context.rectangle(0.0, 0.0, width, height);
    let _ = context.fill();
}
pub fn rgba_to_cairo_argb_bytes(image: &RgbaImage) -> Vec<u8> {
    image
        .par_chunks_exact(4)
        .flat_map_iter(|pixel| {
            let r = pixel[0] as u32;
            let g = pixel[1] as u32;
            let b = pixel[2] as u32;
            let a = pixel[3] as u32;

            let pr = ((r * a + 127) / 255) as u8;
            let pg = ((g * a + 127) / 255) as u8;
            let pb = ((b * a + 127) / 255) as u8;

            [pb, pg, pr, a as u8]
        })
        .collect()
}
pub fn cairo_argb_to_rgba_image(width: u32, height: u32, stride: usize, data: &[u8]) -> RgbaImage {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height as usize {
        let row = &data[(y * stride)..(y * stride + (width as usize * 4))];
        for chunk in row.as_chunks::<4>().0 {
            let b = chunk[0] as u32;
            let g = chunk[1] as u32;
            let r = chunk[2] as u32;
            let a = chunk[3] as u32;

            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            if a == 255 {
                out.extend_from_slice(&[chunk[2], chunk[1], chunk[0], 255]);
                continue;
            }

            let rr = ((r * 255 + (a / 2)) / a).min(255) as u8;
            let gg = ((g * 255 + (a / 2)) / a).min(255) as u8;
            let bb = ((b * 255 + (a / 2)) / a).min(255) as u8;
            out.extend_from_slice(&[rr, gg, bb, a as u8]);
        }
    }

    ImageBuffer::from_raw(width, height, out).unwrap_or_else(|| RgbaImage::new(width, height))
}

/// Exponent of the quarter-superellipse every rounded corner in the app uses.
///
/// Corners are superellipses (`|u/r|^n + |v/r|^n = 1`) with n = 4 — "squircles" —
/// rather than circular arcs, so the edge leaves the straight side with zero
/// curvature instead of the tangent break a circle has. [`rounded_rect_path`]
/// draws this shape, and the video editor rasterizes the same one into its
/// exported alpha mask via [`squircle_rounded_rect_contains`].
pub const CORNER_SUPERELLIPSE_EXPONENT: f64 = 4.0;

/// True when `(x, y)` lies inside a `width` x `height` rounded rectangle whose
/// corners are quarter-superellipses ([`CORNER_SUPERELLIPSE_EXPONENT`]).
///
/// Top-left based coordinates. This is the implicit form of the shape
/// [`rounded_rect_path`] draws, so callers that need to rasterize the corner
/// (rather than stroke it) get the identical profile.
pub fn squircle_rounded_rect_contains(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) -> bool {
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let radius = radius.clamp(0.0, width.min(height) / 2.0);
    let (hw, hh) = (width / 2.0, height / 2.0);
    let dx = (x - hw).abs();
    let dy = (y - hh).abs();
    if dx > hw || dy > hh {
        return false;
    }
    if radius <= 0.0 {
        return true;
    }
    // Distance into the corner box per axis; zero along a straight side.
    let ax = (dx - (hw - radius)).max(0.0) / radius;
    let ay = (dy - (hh - radius)).max(0.0) / radius;
    let n = CORNER_SUPERELLIPSE_EXPONENT;
    ax.powf(n) + ay.powf(n) <= 1.0
}

/// Closed rounded-rectangle outline at absolute coordinates. Radius is clamped
/// so an inward expansion (a frame band painted inside the card edge) can never
/// hand cairo a negative radius, which would poison the context status.
///
/// Corners are smooth continuous-curvature (squircle) blends, not circular
/// arcs: a circle jumps from curvature 0 on the straight edge to 1/r at the
/// tangent point, which reads as "a curve stuck onto straight lines". Each
/// corner here is a quarter-superellipse (see [`CORNER_SUPERELLIPSE_EXPONENT`])
/// that leaves the edge with zero curvature and peaks mid-corner, so the edge
/// flows into the curve the way modern window frames do.
pub fn rounded_rect_path(
    context: &cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    grown_rounded_rect_path(context, x, y, width, height, radius, 0.0);
}

/// The outline of the rounded rect grown by `grow`, or shrunk when negative.
pub fn grown_rounded_rect_path(
    context: &cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
    grow: f64,
) {
    if width + grow * 2.0 <= 0.01 || height + grow * 2.0 <= 0.01 {
        return;
    }
    if radius <= 0.0 {
        context.rectangle(x - grow, y - grow, width + grow * 2.0, height + grow * 2.0);
        return;
    }
    context.new_sub_path();
    for (index, (px, py)) in rounded_rect_outline(x, y, width, height, radius, grow)
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            context.move_to(px, py);
        } else {
            context.line_to(px, py);
        }
    }
    context.close_path();
}

/// Points round a rounded rect grown by `grow`.
///
/// Each corner is a quarter superellipse. Adding the growth to its radius
/// would not give a parallel curve, and a band built that way leaves slivers
/// of backdrop at the corners, so every point instead moves `grow` along the
/// corner's own normal.
pub fn rounded_rect_outline(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
    grow: f64,
) -> Vec<(f64, f64)> {
    let radius = radius.clamp(0.0, (width.min(height) / 2.0).max(0.0));
    if radius <= 0.001 {
        let (left, top) = (x - grow, y - grow);
        let (right, bottom) = (x + width + grow, y + height + grow);
        return vec![(right, top), (right, bottom), (left, bottom), (left, top)];
    }
    // Past its tightest curve an inward offset folds over itself.
    if -grow > radius * 0.39 {
        return rounded_rect_outline(
            x - grow,
            y - grow,
            (width + grow * 2.0).max(0.0),
            (height + grow * 2.0).max(0.0),
            radius + grow,
            0.0,
        );
    }
    // `|cos|^(2/n)` shaping via sqrt, exact for the shared exponent (n = 4).
    // Curvature is zero where the corner leaves the straight edge and maximal
    // at 45 degrees: no tangent break, no "curve then straight line" step.
    const SEGMENTS_PER_CORNER: usize = 16;
    let (right, bottom) = (x + width, y + height);
    // (center_x, center_y, start_angle) in path order: TR, BR, BL, TL.
    let corners = [
        (right - radius, y + radius, -std::f64::consts::FRAC_PI_2),
        (right - radius, bottom - radius, 0.0),
        (x + radius, bottom - radius, std::f64::consts::FRAC_PI_2),
        (x + radius, y + radius, std::f64::consts::PI),
    ];
    let mut points = Vec::with_capacity(4 * (SEGMENTS_PER_CORNER + 1));
    for (center_x, center_y, start) in corners {
        for step in 0..=SEGMENTS_PER_CORNER {
            let angle =
                start + (step as f64) / (SEGMENTS_PER_CORNER as f64) * std::f64::consts::FRAC_PI_2;
            let (sine, cosine) = angle.sin_cos();
            let shape = |v: f64| v.signum() * v.abs().sqrt();
            let (ux, uy) = (shape(cosine), shape(sine));
            let (nx, ny) = (ux.powi(3), uy.powi(3));
            let length = nx.hypot(ny).max(1e-9);
            points.push((
                center_x + radius * ux + grow * nx / length,
                center_y + radius * uy + grow * ny / length,
            ));
        }
    }
    points
}

/// Styles whose main border joins the image rather than leaving a gap.
pub fn frame_has_attached_border(style: FrameStyle) -> bool {
    matches!(
        style,
        FrameStyle::Default
            | FrameStyle::InsetLight
            | FrameStyle::InsetDark
            | FrameStyle::Border
            | FrameStyle::Retro
    )
}

/// Fill a band using the image's exact corner outline. Outside bands paint
/// before the image and overlap its antialiased edge by one pixel.
pub fn paint_attached_frame_border(
    context: &cairo::Context,
    image_rect: &super::composition::FloatRect,
    radius: f64,
    thickness: f64,
    color: DrawColor,
    inset: bool,
) {
    if thickness <= 0.01 || image_rect.width <= 0.0 || image_rect.height <= 0.0 {
        return;
    }
    let outer = if inset { 0.0 } else { thickness };
    let inner = if inset { thickness } else { 1.0 };
    let _ = context.save();
    context.new_path();
    context.set_fill_rule(cairo::FillRule::EvenOdd);
    let r = image_rect;
    grown_rounded_rect_path(context, r.x, r.y, r.width, r.height, radius, outer);
    grown_rounded_rect_path(context, r.x, r.y, r.width, r.height, radius, -inner);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    let _ = context.fill();
    let _ = context.restore();
}

/// Colour of the hairline along Pearl's inner edge.
pub const PEARL_INNER_LINE: DrawColor = DrawColor {
    r: 0.12,
    g: 0.14,
    b: 0.18,
    a: 0.35,
};

/// Width of the hairline along Pearl's inner edge, for `unit` device pixels
/// per preset unit.
pub fn pearl_inner_line_width(unit: f64) -> f64 {
    (0.75 * unit).max(0.3)
}

/// Pearl's white inset band reads on a dark screenshot but vanishes on a
/// light one, where it looked exactly like Clean. A faint dark hairline
/// along the band's inner edge keeps it visible on any picture. No-op for
/// every other style.
pub fn paint_inset_inner_line(
    context: &cairo::Context,
    image_rect: &super::composition::FloatRect,
    radius: f64,
    thickness: f64,
    unit: f64,
    style: FrameStyle,
) {
    if style != FrameStyle::InsetLight || thickness <= 0.01 {
        return;
    }
    let line = pearl_inner_line_width(unit);
    let inset = |by: f64| super::composition::FloatRect {
        x: image_rect.x + by,
        y: image_rect.y + by,
        width: image_rect.width - by * 2.0,
        height: image_rect.height - by * 2.0,
    };
    let outer = inset(thickness);
    if outer.width <= line * 2.0 || outer.height <= line * 2.0 {
        return;
    }
    let inner = inset(thickness + line);
    let _ = context.save();
    context.new_path();
    context.set_fill_rule(cairo::FillRule::EvenOdd);
    rounded_rect_path(
        context,
        outer.x,
        outer.y,
        outer.width,
        outer.height,
        (radius - thickness).max(0.0),
    );
    rounded_rect_path(
        context,
        inner.x,
        inner.y,
        inner.width,
        inner.height,
        (radius - thickness - line).max(0.0),
    );
    let c = PEARL_INNER_LINE;
    context.set_source_rgba(c.r, c.g, c.b, c.a);
    let _ = context.fill();
    let _ = context.restore();
}

/// Whether a style's outside border is laid under the card as well as
/// stroked around it; see [`paint_frame_underlay`].
pub fn frame_needs_underlay(style: FrameStyle, border_thickness: f64) -> bool {
    let spec = style.spec();
    border_thickness > 0.0
        && !spec.liquid
        && !spec.inset_border
        && !frame_has_attached_border(style)
}

/// The outside border's colour from one pixel inside the card out to the
/// border's outer edge, painted before the card. The card is clipped to its
/// outline, so its anti-aliased rim would otherwise blend with whatever is
/// behind it and the rounded corners show a rough seam of background between
/// picture and border; over this band the rim blends into the border instead.
pub fn paint_frame_underlay(
    context: &cairo::Context,
    rect: &super::composition::FloatRect,
    radius: f64,
    thickness: f64,
    color: DrawColor,
) {
    if thickness <= 0.01 || rect.width <= 2.0 || rect.height <= 2.0 {
        return;
    }
    let _ = context.save();
    context.new_path();
    context.set_fill_rule(cairo::FillRule::EvenOdd);
    let r = rect;
    grown_rounded_rect_path(context, r.x, r.y, r.width, r.height, radius, thickness);
    grown_rounded_rect_path(context, r.x, r.y, r.width, r.height, radius, -1.0);
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    let _ = context.fill();
    let _ = context.restore();
}

/// A glass frame preset (Frost, Smoke, Prism) resolved to device pixels.
///
/// The glass is drawn over whatever is already painted under the band, with
/// blend operators: the wallpaper seen through a lifted, vivid band with a
/// bright lip along the outer edge (strongest at the top, where the light
/// comes from) and a faint contact line against the card. Frost is the
/// exception: one even milky veil with a crisp edge and no lip, rim or
/// contact line of its own. Everything is vector paint on the card's own
/// outline, so the preview, a drag, a tilted pose, the inspector swatches
/// and the export all look the same and stay anti-aliased at the corners.
pub struct LiquidFrame {
    style: crate::capture::editor::types::FrameStyle,
    /// Band width: the preset's border plus its outer rim.
    gap: f64,
    /// Device pixels per preset unit, for the lip's inset.
    unit: f64,
    /// The metal's colour.
    tint: DrawColor,
}

impl LiquidFrame {
    /// Resolve a glass preset into device-pixel geometry. `thickness` is the
    /// caller's own resolved band thickness in `unit`-scaled units (the
    /// editors store the preset's value), falling back to the preset when the
    /// caller has none. `None` for any other preset or a collapsed band.
    pub fn resolve(
        style: crate::capture::editor::types::FrameStyle,
        thickness: f64,
        unit: f64,
    ) -> Option<Self> {
        let spec = style.spec();
        if !spec.liquid {
            return None;
        }
        let band = if thickness > 0.01 {
            thickness
        } else {
            spec.border_thickness
        };
        let gap = (band + spec.outer1.map_or(0.0, |outer| outer.thickness)) * unit;
        (gap > 0.5).then_some(Self {
            style,
            gap,
            unit,
            tint: spec.border_color,
        })
    }

    pub fn tinted(mut self, tint: DrawColor) -> Self {
        self.tint = tint;
        self
    }

    /// Paint the glass. `top`/`bottom` are the card's vertical extent in the
    /// context's current user space and `path` adds a closed card outline
    /// expanded outward by its argument (negative insets it), so the static
    /// renderers' rounded rects and the Motion renderer's projected quads
    /// share one recipe.
    pub fn paint<F>(&self, context: &cairo::Context, top: f64, bottom: f64, path: F)
    where
        F: Fn(&cairo::Context, f64),
    {
        use crate::capture::editor::types::FrameStyle;
        use cairo::{FillRule, LinearGradient, Operator};
        let gap = self.gap;
        let (top, bottom) = (top - gap, bottom.max(top + 1.0) + gap);
        let lit = |high: f64, low: f64| {
            let gradient = LinearGradient::new(0.0, top, 0.0, bottom);
            gradient.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, high);
            gradient.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, low);
            gradient
        };
        // The band starts just under the card so it covers the card's own
        // antialiased edge instead of leaving a seam beside it.
        let band = |context: &cairo::Context| {
            context.new_path();
            context.set_fill_rule(FillRule::EvenOdd);
            path(context, gap);
            path(context, -0.6);
        };
        let _ = context.save();

        match self.style {
            FrameStyle::LiquidGlass => {
                let _ = liquid_glass::paint(context, gap, &path);
                let _ = context.restore();
                return;
            }
            FrameStyle::LiquidMetal => {
                self.paint_metal(context, &path);
                let _ = context.restore();
                return;
            }
            _ => {}
        }

        // Body.
        match self.style {
            FrameStyle::GlassDark => {
                // Smoke: the wallpaper multiplied down to ~40%, which keeps
                // its hue vivid, a touch deeper toward the card.
                band(context);
                context.set_operator(Operator::Multiply);
                context.set_source_rgb(0.40, 0.40, 0.40);
                let _ = context.fill();
                context.new_path();
                path(context, gap * 0.4);
                path(context, -0.6);
                context.set_source_rgb(0.90, 0.90, 0.90);
                let _ = context.fill();
                context.set_operator(Operator::Over);
            }
            FrameStyle::Liquid => {
                // Prism: the wallpaper itself, lifted by a light wash.
                band(context);
                context.set_operator(Operator::Add);
                let _ = context.set_source(lit(0.16, 0.09));
                let _ = context.fill();
            }
            _ => {
                band(context);
                context.set_source_rgba(1.0, 1.0, 1.0, 0.45);
                let _ = context.fill();
                let _ = context.restore();
                return;
            }
        }
        context.set_fill_rule(FillRule::Winding);

        // Bright outer lip, one band-pixel in from the outer edge. Smoke has
        // none, and Frost's veil is its own edge, so only Prism keeps one.
        if self.style != FrameStyle::GlassDark {
            context.set_operator(Operator::Add);
            context.new_path();
            path(context, gap - 0.75 * self.unit.clamp(1.0, 1.5));
            context.set_line_width(1.5);
            let _ = context.set_source(lit(0.30, 0.10));
            let _ = context.stroke();
        }

        // Faint contact line where the glass meets the card.
        context.set_operator(Operator::Over);
        context.new_path();
        path(context, 0.5);
        context.set_line_width(1.0);
        context.set_source_rgba(0.0, 0.0, 0.0, 0.18);
        let _ = context.stroke();

        let _ = context.restore();
    }
}

fn is_chrome(tint: DrawColor) -> bool {
    let t = [tint.r, tint.g, tint.b];
    let (high, low) = (
        t.iter().copied().fold(0.0, f64::max),
        t.iter().copied().fold(1.0, f64::min),
    );
    high - low < 0.08 && low > 0.8
}

/// Angles round the card, in degrees clockwise from its right side, and the
/// part of the metal's ramp seen there. Close pairs make the sharp glints.
const METAL_STOPS: [(f64, usize); 21] = [
    (-180.0, 3),
    (-152.0, 2),
    (-136.0, 0),
    (-114.0, 0),
    (-112.0, 4),
    (-105.0, 5),
    (-101.0, 6),
    (-97.0, 0),
    (-58.0, 0),
    (-36.0, 1),
    (-22.0, 0),
    (-5.0, 0),
    (1.0, 6),
    (9.0, 3),
    (28.0, 4),
    (42.0, 0),
    (52.0, 1),
    (72.0, 2),
    (100.0, 3),
    (140.0, 2),
    (180.0, 3),
];

/// White, pale, mid, dark, black, and the two colours of a glint. Chrome is a
/// cool silver that takes its hues from around it; any other tint is shaded
/// from itself.
fn metal_ramp(tint: DrawColor) -> [[f64; 3]; 7] {
    let t = [tint.r, tint.g, tint.b];
    if is_chrome(tint) {
        return [
            [0.93, 0.95, 0.98],
            [0.82, 0.85, 0.92],
            [0.70, 0.74, 0.84],
            [0.30, 0.33, 0.50],
            [0.17, 0.19, 0.34],
            [0.76, 0.79, 0.88],
            [1.00, 1.00, 1.00],
        ];
    }
    let shade = |k: f64| t.map(|v| v * k);
    let wash = |k: f64| t.map(|v| v + (1.0 - v) * k);
    [
        wash(0.72),
        wash(0.38),
        shade(0.82),
        shade(0.42),
        shade(0.16),
        shade(0.62),
        wash(0.55),
    ]
}

impl LiquidFrame {
    /// The area between the card and the outer edge of the frame.
    fn ring<F: Fn(&cairo::Context, f64)>(&self, context: &cairo::Context, path: &F) {
        context.new_path();
        context.set_fill_rule(cairo::FillRule::EvenOdd);
        path(context, self.gap);
        // A touch under the card, so nothing shows between them.
        path(context, -0.9);
    }

    fn line<F: Fn(&cairo::Context, f64)>(
        context: &cairo::Context,
        path: &F,
        expand: f64,
        width: f64,
    ) {
        context.new_path();
        path(context, expand);
        context.set_line_width(width);
        let _ = context.stroke();
    }

    /// A thin metal band whose reflections turn with the card's edge.
    fn paint_metal<F: Fn(&cairo::Context, f64)>(&self, context: &cairo::Context, path: &F) {
        let gap = self.gap;
        context.new_path();
        path(context, gap);
        let Ok((x1, y1, x2, y2)) = context.path_extents() else {
            return;
        };
        let (cx, cy) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
        let (rx, ry) = (x2 - x1, y2 - y1);
        let ramp = metal_ramp(self.tint);
        // A sweep of wedges from the centre stands in for a conic gradient.
        let mesh = cairo::Mesh::new();
        for pair in METAL_STOPS.windows(2) {
            let [(a, from), (b, to)] = [pair[0], pair[1]];
            let steps = ((b - a) / 15.0).ceil().max(1.0) as usize;
            let colour =
                |t: f64| [0, 1, 2].map(|i| ramp[from][i] + (ramp[to][i] - ramp[from][i]) * t);
            for step in 0..steps {
                let (t0, t1) = (step as f64 / steps as f64, (step + 1) as f64 / steps as f64);
                let at = |t: f64| {
                    let (sin, cos) = (a + (b - a) * t).to_radians().sin_cos();
                    (cx + cos * rx, cy + sin * ry)
                };
                let (p0, p1) = (at(t0), at(t1));
                mesh.begin_patch();
                mesh.move_to(cx, cy);
                mesh.line_to(p0.0, p0.1);
                mesh.line_to(p1.0, p1.1);
                mesh.line_to(cx, cy);
                let (c0, c1) = (colour(t0), colour(t1));
                for (corner, c) in [c0, c0, c1, c1].into_iter().enumerate() {
                    mesh.set_corner_color_rgb(
                        cairo::MeshCorner::try_from(corner as u32)
                            .unwrap_or(cairo::MeshCorner::MeshCorner0),
                        c[0],
                        c[1],
                        c[2],
                    );
                }
                mesh.end_patch();
            }
        }
        // Read what surrounds the band before it is covered.
        let around = liquid_glass::surroundings(context, gap, path);
        self.ring(context, path);
        let _ = context.set_source(&mesh);
        let _ = context.fill();
        if let Some((around, left, top, cell)) = around {
            // A coloured metal keeps more of its own hue than chrome does.
            let strength = if is_chrome(self.tint) { 1.0 } else { 0.4 };
            let _ = context.save();
            self.ring(context, path);
            context.clip();
            context.identity_matrix();
            context.translate(left, top);
            context.scale(cell, cell);
            if context.set_source_surface(&around, 0.0, 0.0).is_ok() {
                context.source().set_extend(cairo::Extend::Pad);
                context.source().set_filter(cairo::Filter::Bilinear);
                // Its colour first, then some of its light and shade.
                context.set_operator(cairo::Operator::HslColor);
                let _ = context.paint_with_alpha(0.4 * strength);
                context.set_operator(cairo::Operator::Over);
                let _ = context.paint_with_alpha(0.12 * strength);
            }
            let _ = context.restore();
        }
        // The tube's shine and its two edges.
        context.set_source_rgba(1.0, 1.0, 1.0, 0.28);
        Self::line(context, path, gap * 0.58, gap * 0.22);
        context.set_source_rgba(0.0, 0.0, 0.0, 0.14);
        Self::line(context, path, gap - 0.5, 1.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dump_checkerboard_for_artifact_debug() {
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 560, 300).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");
        draw_canvas_checkerboard_background(&context, 560, 300, None, false);
        surface.flush();
        drop(context);
        // analyze: count pixels differing from the two expected tile colors
        let stride = surface.stride() as usize;
        let data = surface.data().expect("data");
        let mut unexpected = 0usize;
        for y in 0..300usize {
            let row = &data[(y * stride)..];
            for x in 0..560usize {
                let b = row[x * 4] as i32;
                let g = row[x * 4 + 1] as i32;
                let r = row[x * 4 + 2] as i32;
                let is_base = (r - 20).abs() <= 2 && (g - 20).abs() <= 2 && (b - 20).abs() <= 2;
                let is_tile = (r - 29).abs() <= 2 && (g - 29).abs() <= 2 && (b - 29).abs() <= 2;
                if !is_base && !is_tile {
                    unexpected += 1;
                }
            }
        }
        let png = crate::capture::editor::render::cairo_argb_to_rgba_image(560, 300, stride, &data);
        let _ = image::save_buffer(
            "/tmp/checker_test.png",
            &png,
            560,
            300,
            image::ColorType::Rgba8,
        );
        assert_eq!(
            unexpected, 0,
            "checkerboard produced non-tile pixels: {unexpected}"
        );
    }

    use super::*;

    #[test]
    fn crop_handles_contrast_with_light_and_dark_and_extend_beyond_image() {
        for scale in [0.1, 0.5, 1.0, 2.0] {
            for background in [0.0, 1.0] {
                let mut surface =
                    cairo::ImageSurface::create(cairo::Format::ARgb32, 300, 300).expect("surface");
                let context = cairo::Context::new(&surface).expect("context");
                context.set_source_rgb(background, background, background);
                context.paint().unwrap();
                context.translate(40.0, 40.0);
                context.scale(scale, scale);
                draw_crop_overlay(
                    &context,
                    100.0,
                    100.0,
                    Rect {
                        x: 0,
                        y: 0,
                        width: 100,
                        height: 100,
                    },
                    true,
                    scale,
                );
                drop(context);
                surface.flush();
                let stride = surface.stride() as usize;
                let data = surface.data().expect("surface data");
                let image = cairo_argb_to_rgba_image(300, 300, stride, &data);
                let pixels = (33..40)
                    .flat_map(|x| (33..47).map(move |y| (x, y)))
                    .map(|(x, y)| image.get_pixel(x, y).0[0]);
                let contrast = if background == 1.0 {
                    pixels.min().unwrap() < 100
                } else {
                    pixels.max().unwrap() > 150
                };
                assert!(
                    contrast,
                    "handle must contrast outside the image at scale {scale} on {background}"
                );
            }
        }
    }

    #[test]
    fn partial_annotation_is_clipped_to_composition_canvas_bounds() {
        let mut transform = super::super::types::ViewTransform::for_image(16.0, 16.0);
        transform.has_background = true;
        transform.canvas_width = 24.0;
        transform.canvas_height = 24.0;
        transform.image_rect_x = 4.0;
        transform.image_rect_y = 4.0;

        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 32, 32).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");
        context.save().unwrap();
        clip_annotation_content_to_canvas(&context, transform);
        draw_annotation_action(
            &context,
            &AnnotationAction::Line {
                start: Point { x: -20.0, y: 5.0 },
                end: Point { x: 30.0, y: 5.0 },
                color: DrawColor::new(1.0, 0.0, 0.0, 1.0),
                stroke_size: 3.0,
                shadow: false,
            },
        );
        context.restore().unwrap();
        drop(context);
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("surface data");
        let image = cairo_argb_to_rgba_image(32, 32, stride, &data);

        assert!(image.get_pixel(1, 5).0[0] > 200);
        assert!(image.get_pixel(19, 5).0[0] > 200);
        assert_eq!(image.get_pixel(21, 5).0[3], 0);
    }

    #[test]
    fn paint_surface_with_filter_sets_requested_filter() {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 4, 4).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");

        paint_surface_with_filter(&context, &surface, 0.0, 0.0, cairo::Filter::Nearest);

        assert_eq!(context.source().filter(), cairo::Filter::Nearest);
    }

    #[test]
    fn frost_paints_one_even_veil_across_the_band() {
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 200, 200).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");
        context.set_source_rgb(60.0 / 255.0, 90.0 / 255.0, 200.0 / 255.0);
        context.paint().expect("fill");
        let frame = LiquidFrame::resolve(FrameStyle::GlassLight, 2.5, 1.0).expect("frost frame");
        frame.paint(&context, 50.0, 150.0, |path, expand| {
            rounded_rect_path(
                path,
                50.0 - expand,
                50.0 - expand,
                100.0 + expand * 2.0,
                100.0 + expand * 2.0,
                16.0 + expand,
            );
        });
        drop(context);
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("data");
        let image = cairo_argb_to_rgba_image(200, 200, stride, &data);

        let base = *image.get_pixel(20, 20);
        let veil = |channel: usize| 0.45 * 255.0 + 0.55 * f64::from(base[channel]);
        let assert_veil = |label: &str, pixel: &image::Rgba<u8>| {
            for channel in 0..3 {
                assert!(
                    (f64::from(pixel[channel]) - veil(channel)).abs() <= 2.0,
                    "{label} at {pixel:?}: channel {channel} should be one 45% white veil over {base:?}"
                );
            }
        };
        for x in [80, 100, 120] {
            for y in [47, 48, 151, 152] {
                assert_veil("horizontal band", image.get_pixel(x, y));
            }
        }
        for y in [80, 100, 120] {
            for x in [47, 48, 151, 152] {
                assert_veil("vertical band", image.get_pixel(x, y));
            }
        }
        assert_eq!(
            *image.get_pixel(47, 47),
            base,
            "Frost must follow the rounded corner instead of filling its cut-out"
        );
    }

    #[test]
    fn editor_image_filter_uses_good_when_downscaling() {
        assert_eq!(editor_image_filter_for_scale(0.75), cairo::Filter::Good);
        assert_eq!(editor_image_filter_for_scale(0.25), cairo::Filter::Good);
    }

    #[test]
    fn interactive_frames_use_a_cheap_image_filter() {
        assert_eq!(
            editor_interactive_image_filter(),
            cairo::Filter::Bilinear,
            "Dragging must not pay the multi-millisecond `Good` resample per frame"
        );
    }

    #[test]
    fn interactive_blit_is_orders_of_magnitude_cheaper_than_the_quality_one() {
        // Guards the reason the interactive filter exists: if a future change makes
        // `Good` cheap again this can be relaxed, but the pointer-rate path must not
        // silently fall back to the quality resample.
        let source =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 3840, 2160).expect("source surface");
        {
            let context = cairo::Context::new(&source).expect("source context");
            let gradient = cairo::LinearGradient::new(0.0, 0.0, 3840.0, 2160.0);
            gradient.add_color_stop_rgb(0.0, 0.2, 0.3, 0.5);
            gradient.add_color_stop_rgb(1.0, 0.8, 0.6, 0.4);
            context.set_source(&gradient).unwrap();
            context.paint().unwrap();
        }
        let target =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 1400, 800).expect("target surface");
        let scale = 1400.0 / 3840.0;

        // Best of a few passes per filter, with a throwaway warm-up first. A cold
        // first blit pays page faults, allocating the filter's scratch buffers and
        // a cold CPU, and on a shared runner that overhead can be larger than the
        // resample this test is about — a single sample then measures the setup
        // cost rather than the filter. The minimum over repeated passes is the
        // filter's own cost, because noise only ever adds time.
        let time_blit = |filter: cairo::Filter| {
            let mut best = std::time::Duration::MAX;
            for pass in 0..4 {
                let context = cairo::Context::new(&target).expect("target context");
                let start = std::time::Instant::now();
                for _ in 0..3 {
                    context.save().unwrap();
                    context.scale(scale, scale);
                    context.set_source_surface(&source, 0.0, 0.0).unwrap();
                    context.source().set_filter(filter);
                    context.paint().unwrap();
                    let _ = context.restore();
                }
                if pass > 0 {
                    best = best.min(start.elapsed() / 3);
                }
            }
            best
        };

        time_blit(editor_image_filter_for_scale(scale));
        let interactive = time_blit(editor_interactive_image_filter());
        let quality = time_blit(editor_image_filter_for_scale(scale));
        assert!(
            interactive * 4 < quality,
            "interactive blit ({interactive:?}) should be far cheaper than the quality blit ({quality:?})"
        );
    }

    #[test]
    fn editor_image_filter_stays_smooth_at_full_scale_and_above() {
        assert_eq!(editor_image_filter_for_scale(1.0), cairo::Filter::Good);
        assert_eq!(editor_image_filter_for_scale(1.2), cairo::Filter::Good);
        assert_eq!(editor_image_filter_for_scale(2.0), cairo::Filter::Good);
    }

    #[test]
    fn number_presets_remain_legible_in_a_quarter_scale_preview() {
        use cairo::{Context, Format, ImageSurface};

        for size in NumberSize::ALL {
            let mut surface = ImageSurface::create(Format::ARgb32, 64, 64).unwrap();
            let context = Context::new(&surface).unwrap();
            context.scale(0.25, 0.25);
            draw_annotation_action(
                &context,
                &AnnotationAction::Number {
                    position: Point { x: 128.0, y: 128.0 },
                    number: 1,
                    color: DrawColor::new(0.0, 0.0, 1.0, 1.0),
                    style: NumberingStyle::Numeric,
                    size,
                    marker_scale: 4.0,
                    shadow: false,
                    tail: None,
                },
            );
            drop(context);
            let stride = surface.stride() as usize;
            let data = surface.data().unwrap();
            let image = cairo_argb_to_rgba_image(64, 64, stride, &data);
            let edge = 32 + size.radius() as u32;
            assert_eq!(image.get_pixel(edge - 2, 32)[3], 255);
            assert_eq!(image.get_pixel(edge + 2, 32)[3], 0);
        }
    }

    #[test]
    fn selection_handles_do_not_stroke_a_line_to_a_previous_number() {
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 220, 220).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");

        draw_number(
            &context,
            Point { x: 190.0, y: 190.0 },
            1,
            DrawColor::new(0.95, 0.75, 0.12, 1.0),
            NumberingStyle::Numeric,
            NumberSize::Medium,
        );

        let box_rect = Rect {
            x: 16,
            y: 16,
            width: 48,
            height: 32,
        };
        let box_color = DrawColor::new(0.91, 0.33, 0.13, 1.0);
        draw_box(&context, box_rect, box_color, 3.0);

        let handles =
            crate::capture::editor::selection::action_resize_handles(&AnnotationAction::Box {
                rect: box_rect,
                color: box_color,
                stroke_size: 3.0,
                shadow: false,
            });
        draw_selection_handles(&context, &handles, None, 1.0);
        drop(context);

        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("surface data");
        let image = cairo_argb_to_rgba_image(220, 220, stride, &data);

        // Midpoint between the number badge and the box's top-left handle.
        // A leftover Cairo current-point would stroke a connector through here.
        let pixel = image.get_pixel(100, 100);
        assert_eq!(
            pixel.0[3], 0,
            "selecting a box must not draw a connector to a number marker, got {pixel:?}"
        );
    }

    #[test]
    fn smooth_rounded_rect_path_handles_degenerate_inputs() {
        for (w, h, r) in [
            (100.0, 80.0, 0.0),
            (100.0, 80.0, -4.0),
            (100.0, 80.0, 24.0),
            (100.0, 80.0, 10_000.0),
            (0.0, 80.0, 8.0),
            (100.0, 0.0, 8.0),
        ] {
            let surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, 120, 100).expect("surface");
            let context = cairo::Context::new(&surface).expect("context");
            rounded_rect_path(&context, 10.0, 10.0, w, h, r);
            context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            let _ = context.fill();
            assert!(
                context.status().is_ok(),
                "rounded rect {w}x{h} r={r} poisoned the cairo context"
            );
        }
    }

    #[test]
    fn smooth_rounded_rect_blends_without_a_tangent_step() {
        // 200x200 card, radius 40: a circular arc already cuts the diagonal
        // at ~(12,12); the smooth corner keeps material there and only cuts
        // the extreme corner, so the edge flows into the curve.
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 200, 200).expect("surface");
        let context = cairo::Context::new(&surface).expect("context");
        rounded_rect_path(&context, 0.0, 0.0, 200.0, 200.0, 40.0);
        context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = context.fill();
        drop(context);
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("surface data");
        let image = cairo_argb_to_rgba_image(200, 200, stride, &data);
        assert!(
            image.get_pixel(2, 2).0[3] < 128,
            "extreme corner should stay transparent, got {:?}",
            image.get_pixel(2, 2)
        );
        assert_eq!(
            *image.get_pixel(100, 1),
            image::Rgba([255, 255, 255, 255]),
            "straight edge should reach full extent, got {:?}",
            image.get_pixel(100, 1)
        );
        assert!(
            image.get_pixel(10, 10).0[3] > 200,
            "smooth corner should keep diagonal material a circular arc would cut, got {:?}",
            image.get_pixel(10, 10)
        );
        assert_eq!(
            *image.get_pixel(100, 100),
            image::Rgba([255, 255, 255, 255]),
            "card interior should stay filled, got {:?}",
            image.get_pixel(100, 100)
        );
    }
}
