//! Canvas draw function and render caches (PR 10.19).
//!
//! Owns working-image / background surface caches and the
//! `DrawingArea::set_draw_func` body. Snapshot `EditorState` under the lock,
//! then release before Cairo work. Session/bootstrap entry points stay in
//! `window/mod.rs`.

use crate::capture::editor::ui_support::ui_px_i;
use cairo::{Context, ImageSurface};
use gtk4::{prelude::*, Button, DrawingArea};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::capture::editor::{
    color::selection_hit_padding_for_scale,
    composition::{BackgroundComposition, CompositionLayout, FloatRect},
    image_transform::StaticImageTransform,
    render::{
        blur_background_surface, draw_active_text_input, draw_annotation_action,
        draw_arrow_control_handles, draw_arrow_selection_outline,
        draw_canvas_checkerboard_background, draw_draft_action, draw_rgba_to_context,
        draw_selection_handles, draw_selection_outline, draw_text_edit_border,
        draw_text_edit_handles, frame_has_attached_border, paint_attached_frame_border,
        paint_background_noise, rgba_image_to_surface, text_action_bounds,
        BACKGROUND_BLUR_MAX_RADIUS,
    },
    selection::{action_bounds_with_padding, action_resize_handles},
    state::EditorState,
    studio_watermark::ScreenRect,
    types::{frame_needs_canvas, AnnotationAction, BackgroundStyle, Rect, Tool, ViewTransform},
    ui_support::{DockedBarInset, EDITOR_TOP_CHROME_HEIGHT},
};
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::window::custom_wallpaper_popover::bitmap_to_surface;

use super::motion_mode::MotionRuntime;
use super::motion_render::{paint_card_shadow, static_card_appearance, MotionStage};
use super::studio_mark::{self, StudioMark};

/// Working width for the on-screen gradient fill. A gradient is smooth, so the
/// paint stretches this across the canvas; matching the video editor's preview
/// texture keeps a stop drag cheap, and a drag rebuilds it every frame.
const GRADIENT_PREVIEW_WIDTH: u32 = 480;

/// Cache key for the background surface: the fill style, the blurred-screenshot
/// revision it was built from, the Appearance blur, which wallpaper pixels
/// the surface came from (thumbnail flag plus size), so a landed full-size
/// decode rebuilds instead of leaving the thumbnail stretched, and whether a
/// live point-gradient drag reduced the gradient raster. The blur's
/// quality tier is tracked separately, as the edge the surface was built at, so
/// a burst can bake a cheap blur without invalidating an already-crisp surface.
type BackgroundSignature = (
    BackgroundStyle,
    Option<u64>,
    u64,
    Option<(bool, i32, i32)>,
    bool,
);

/// Downscaled base raster behind the transformed still preview. Annotation
/// changes repaint on a copy of this small surface instead of reconverting the
/// full-resolution screenshot on every click.
pub(super) struct StaticCardBase {
    revision: u64,
    edge: i32,
    quick: bool,
    pub(super) surface: ImageSurface,
    pub(super) scale: f64,
}

/// Surface caches shared by the canvas draw path (working image, background).
#[derive(Clone)]
pub(super) struct CanvasRenderCaches {
    pub working_surface: Rc<RefCell<Option<ImageSurface>>>,
    pub working_revision: Rc<Cell<u64>>,
    pub static_card_base: Rc<RefCell<Option<StaticCardBase>>>,
    pub static_scene_base: Rc<RefCell<Option<(BaseKey, ImageSurface)>>>,
    pub background_surface: Rc<RefCell<Option<ImageSurface>>>,
    pub background_signature: Rc<RefCell<Option<BackgroundSignature>>>,
    /// Long edge the cached background surface was blurred at. `f64::INFINITY`
    /// marks a full-resolution/unblurred surface. A burst only upgrades it, so
    /// a drag never re-blurs a surface that is already crisp enough.
    pub background_edge: Rc<Cell<f64>>,
    /// Everything under the annotations, rastered at the on-screen size.
    pub base_layer: Rc<RefCell<Option<(BaseKey, ImageSurface)>>>,
    /// Base plus static annotations during a drag. The key includes the
    /// action count and any live text or arrow excluded from the raster.
    pub drag_frame: Rc<RefCell<Option<(BaseKey, usize, Option<usize>, ImageSurface)>>>,
}

impl CanvasRenderCaches {
    pub(super) fn new() -> Self {
        Self {
            working_surface: Rc::new(RefCell::new(None)),
            working_revision: Rc::new(Cell::new(0)),
            static_card_base: Rc::new(RefCell::new(None)),
            static_scene_base: Rc::new(RefCell::new(None)),
            background_surface: Rc::new(RefCell::new(None)),
            background_signature: Rc::new(RefCell::new(None)),
            background_edge: Rc::new(Cell::new(f64::INFINITY)),
            base_layer: Rc::new(RefCell::new(None)),
            drag_frame: Rc::new(RefCell::new(None)),
        }
    }
}

/// Everything the cached base layer depends on. Annotations, the draft, the
/// selection chrome and the text box are painted over it, so drawing, typing
/// and selecting never rebuild it.
#[derive(Clone, PartialEq)]
pub(super) struct BaseKey {
    size: (i32, i32),
    device_scale: f64,
    prefers_dark: bool,
    working_revision: u64,
    background_style: BackgroundStyle,
    /// Which wallpaper pixels the fill can use; a landed decode rebuilds.
    background_resolution: Option<(bool, i32, i32)>,
    background_padding: f64,
    background_aspect_ratio: crate::capture::editor::types::CropAspectRatio,
    background_insert: f64,
    background_alignment: crate::capture::editor::types::BackgroundAlignment,
    shadow: (f64, f64, f64, f64),
    background_corner_radius: f64,
    background_noise: f64,
    background_blur: f64,
    border_thickness: f64,
    border_color: crate::capture::editor::types::DrawColor,
    frame_style: crate::capture::editor::types::FrameStyle,
    /// Canvas offset and scale, then image offset and scale, in view pixels.
    view: (f64, f64, f64, f64, f64, f64),
    /// Set while the frozen camera pose is painted instead of the flat image.
    static_transform: Option<StaticImageTransform>,
    quick_effect: bool,
}

/// The wallpaper pixels a Wallpaper fill would be built from right now: the
/// Motion runtime's decode (thumbnail flag and size) or a landed decode in the
/// wallpaper cache. Other fills need nothing decoded.
fn background_resolution(
    style: &BackgroundStyle,
    motion_runtime: &Rc<RefCell<MotionRuntime>>,
    wallpaper_cache: &Rc<RefCell<HashMap<PathBuf, ImageSurface>>>,
) -> Option<(bool, i32, i32)> {
    let BackgroundStyle::Wallpaper(path) = style else {
        return None;
    };
    if let Ok(runtime) = motion_runtime.try_borrow() {
        if runtime.background_surface_path.as_deref() == Some(path.to_string_lossy().as_ref()) {
            if let Some(surface) = runtime.background_surface.as_ref() {
                return Some((
                    runtime.background_surface_is_preview,
                    surface.width(),
                    surface.height(),
                ));
            }
        }
    }
    wallpaper_cache
        .borrow()
        .get(path)
        .map(|surface| (false, surface.width(), surface.height()))
}

/// A transparent raster covering the canvas widget at device resolution,
/// drawn in widget coordinates. None when it would be unreasonably large.
fn offscreen_surface(width: i32, height: i32, device_scale: f64) -> Option<ImageSurface> {
    let pixel_width = (f64::from(width) * device_scale).ceil();
    let pixel_height = (f64::from(height) * device_scale).ceil();
    if !(pixel_width >= 1.0 && pixel_height >= 1.0) || pixel_width * pixel_height > 40_000_000.0 {
        return None;
    }
    let surface = ImageSurface::create(
        cairo::Format::ARgb32,
        pixel_width as i32,
        pixel_height as i32,
    )
    .ok()?;
    surface.set_device_scale(device_scale, device_scale);
    Some(surface)
}

/// Every committed annotation except the one being edited as text. Obfuscate
/// and Focus are baked into the working image, so they are skipped here.
pub(super) fn draw_committed_annotations(
    context: &Context,
    actions: &[AnnotationAction],
    editing_action_index: Option<usize>,
) {
    for (index, action) in actions.iter().enumerate() {
        if Some(index) == editing_action_index
            || matches!(
                action,
                AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
            )
        {
            continue;
        }
        draw_annotation_action(context, action);
    }
}

/// How long the canvas keeps repainting with the cheap image filter after the
/// last Appearance interaction. Long enough to cover the gaps between pointer
/// events in a drag, short enough that the crisp resting frame lands
/// immediately after the pointer stops.
const INTERACTIVE_BURST_TAIL: Duration = Duration::from_millis(150);

/// A burst of pointer-rate Appearance edits.
///
/// The canvas already paints with a cheap filter while a canvas drag is in
/// flight (`EditorState`'s drag fields). A gradient-stop drag, an Appearance
/// slider, or a preset click goes through the inspector instead, so nothing in
/// `EditorState` moves and every repaint paid the quality resample of the
/// working image — the same tens-of-milliseconds blit that made canvas drags
/// stutter before the interactive filter existed. The burst counts those
/// inspector edits: `touch` on every interaction keeps the cheap filter up,
/// and one scheduled wake-up repaints once the edits stop, so the resting
/// frame is crisp again.
#[derive(Clone)]
pub(super) struct InteractivePreview {
    /// While this is in the future the canvas is interactive.
    deadline: Rc<Cell<Option<Instant>>>,
    /// One wake-up is in flight; further touches only push the deadline out.
    scheduled: Rc<Cell<bool>>,
    tail: Duration,
    /// Runs the resting quality repaint when the burst goes quiet.
    queue_draw: Rc<dyn Fn()>,
}

impl InteractivePreview {
    pub(super) fn new(queue_draw: Rc<dyn Fn()>) -> Self {
        Self::with_tail(INTERACTIVE_BURST_TAIL, queue_draw)
    }

    /// The testable seat: a short tail keeps the expiry test quick.
    fn with_tail(tail: Duration, queue_draw: Rc<dyn Fn()>) -> Self {
        Self {
            deadline: Rc::new(Cell::new(None)),
            scheduled: Rc::new(Cell::new(false)),
            tail,
            queue_draw,
        }
    }

    /// Record an edit that repaints the preview. The caller still queues its
    /// own draw; this only keeps that draw on the cheap filter and arranges
    /// the quality repaint that follows.
    pub(super) fn touch(&self) {
        self.deadline.set(Some(Instant::now() + self.tail));
        if !self.scheduled.replace(true) {
            schedule_burst_tail(
                self.deadline.clone(),
                self.scheduled.clone(),
                self.tail,
                self.queue_draw.clone(),
            );
        }
    }

    /// Whether a burst is in flight. Read from the canvas draw function.
    pub(super) fn active(&self) -> bool {
        self.deadline.get().is_some_and(|at| at > Instant::now())
    }
}

/// Wake up once the burst goes quiet. While edits keep arriving the deadline
/// moves, so the callback re-arms instead of painting: during a drag the
/// interaction itself is already queueing frames, and this timer only owes the
/// one quality frame that follows the last edit.
fn schedule_burst_tail(
    deadline: Rc<Cell<Option<Instant>>>,
    scheduled: Rc<Cell<bool>>,
    tail: Duration,
    queue_draw: Rc<dyn Fn()>,
) {
    gtk4::glib::timeout_add_local_once(tail, move || {
        let now = Instant::now();
        match deadline.get() {
            Some(at) if at > now => {
                schedule_burst_tail(deadline, scheduled, at - now, queue_draw);
            }
            _ => {
                scheduled.set(false);
                queue_draw();
            }
        }
    });
}

/// Keep the saved pose for every tool. Only Crop needs to reveal source
/// corners that would otherwise be outside the stage. Fit the projected
/// bounds by changing the temporary composition, never the document camera.
fn preview_layout_for_tool(
    mut layout: CompositionLayout,
    transform: StaticImageTransform,
    tool: Tool,
) -> CompositionLayout {
    if tool != Tool::Crop || transform.is_identity() {
        return layout;
    }
    let (w, h) = (layout.canvas_width, layout.canvas_height);
    let stage = MotionStage::rect_at(0.0, 0.0, w, h);
    let pose = transform.motion_transform();
    let card = super::motion_render::CardLayout::new(layout, stage, pose, (0.5, 0.5));
    let (x, y, width, height) = card.view_bounds();
    if x >= 0.0 && y >= 0.0 && x + width <= w && y + height <= h {
        return layout;
    }
    let fit = (w / width).min(h / height).min(1.0);
    let image = &mut layout.image_rect;
    let cx = image.x + image.width * 0.5 - pose.pos_x * w * 0.5;
    let cy = image.y + image.height * 0.5 - pose.pos_y * h * 0.5;
    image.width *= fit;
    image.height *= fit;
    layout.draw_scale *= fit;
    image.x = (w - width * fit) * 0.5 + (cx - x) * fit + pose.pos_x * w * 0.5 - image.width * 0.5;
    image.y = (h - height * fit) * 0.5 + (cy - y) * fit + pose.pos_y * h * 0.5 - image.height * 0.5;
    layout
}

fn card_composition(
    background_layout: Option<CompositionLayout>,
    image_width: f64,
    image_height: f64,
    background_alignment: crate::capture::editor::types::BackgroundAlignment,
    background_corner_radius: f64,
    background_aspect_ratio: crate::capture::editor::types::CropAspectRatio,
    frame_style: crate::capture::editor::types::FrameStyle,
    border_thickness: f64,
) -> CompositionLayout {
    background_layout.unwrap_or_else(|| {
        BackgroundComposition::new(image_width, image_height)
            .with_style(BackgroundStyle::None)
            .with_padding(0.0)
            .with_alignment(background_alignment)
            .with_corner_radius(background_corner_radius)
            .with_aspect_ratio(background_aspect_ratio)
            .with_frame_style(frame_style)
            .with_frame_border_thickness(border_thickness)
            .compute()
    })
}

fn update_canvas_image_transform(
    transform: &mut ViewTransform,
    canvas: ViewTransform,
    layout: CompositionLayout,
    has_canvas: bool,
) {
    transform.offset_x = canvas.offset_x + layout.image_rect.x * canvas.scale;
    transform.offset_y = canvas.offset_y + layout.image_rect.y * canvas.scale;
    transform.scale = canvas.scale * layout.draw_scale;
    transform.image_rect_x = layout.image_rect.x;
    transform.image_rect_y = layout.image_rect.y;
    transform.canvas_draw_scale = layout.draw_scale;
    transform.canvas_offset_x = canvas.offset_x;
    transform.canvas_offset_y = canvas.offset_y;
    transform.canvas_scale = canvas.scale;
    transform.canvas_width = layout.canvas_width;
    transform.canvas_height = layout.canvas_height;
    transform.has_background = has_canvas;
}

pub(super) fn static_card_base_surface(
    cache: &Rc<RefCell<Option<StaticCardBase>>>,
    working_image: &RgbaImage,
    working_revision: u64,
    target_edge: i32,
    quick: bool,
) -> Option<StaticCardBase> {
    let (source_w, source_h) = working_image.dimensions();
    let source_long = source_w.max(source_h).max(1) as f64;
    let edge = (f64::from(target_edge.max(1)).min(source_long)).max(1.0);
    let edge = edge.round() as i32;
    if let Some(cached) = cache.borrow().as_ref() {
        if cached.revision == working_revision && cached.edge == edge && cached.quick == quick {
            return Some(StaticCardBase {
                revision: cached.revision,
                edge: cached.edge,
                quick,
                surface: cached.surface.clone(),
                scale: cached.scale,
            });
        }
    }
    let scale = (f64::from(edge) / source_long).min(1.0);
    let surface = if scale < 0.999 {
        let scaled_w = ((f64::from(source_w) * scale).round() as u32).max(1);
        let scaled_h = ((f64::from(source_h) * scale).round() as u32).max(1);
        let scaled = if quick {
            // Sample just the display-sized grid. A full triangle resize of a
            // large capture would block the next slider event on the GTK thread.
            RgbaImage::from_fn(scaled_w, scaled_h, |x, y| {
                let sx = ((x as f64 + 0.5) * f64::from(source_w) / f64::from(scaled_w)) as u32;
                let sy = ((y as f64 + 0.5) * f64::from(source_h) / f64::from(scaled_h)) as u32;
                *working_image.get_pixel(sx, sy)
            })
        } else {
            image::imageops::resize(
                working_image,
                scaled_w,
                scaled_h,
                image::imageops::FilterType::Triangle,
            )
        };
        rgba_image_to_surface(&scaled)?
    } else {
        rgba_image_to_surface(working_image)?
    };
    let base = StaticCardBase {
        revision: working_revision,
        edge,
        quick,
        surface,
        scale,
    };
    *cache.borrow_mut() = Some(StaticCardBase {
        revision: base.revision,
        edge: base.edge,
        quick,
        surface: base.surface.clone(),
        scale: base.scale,
    });
    Some(base)
}

fn paint_static_motion_card(
    context: &Context,
    surface: &ImageSurface,
    layout: CompositionLayout,
    canvas: ViewTransform,
    transform: StaticImageTransform,
    appearance: &crate::recording::editor::model::MotionAppearance,
    _quick: bool,
) {
    let stage = MotionStage::rect_at(0.0, 0.0, layout.canvas_width, layout.canvas_height);
    let _ = context.save();
    context.rectangle(
        canvas.offset_x,
        canvas.offset_y,
        layout.canvas_width * canvas.scale,
        layout.canvas_height * canvas.scale,
    );
    context.clip();
    context.translate(canvas.offset_x, canvas.offset_y);
    context.scale(canvas.scale, canvas.scale);
    context.set_operator(cairo::Operator::Over);
    super::motion_render::draw_frozen_card_filtered(
        context,
        surface,
        layout,
        stage,
        transform.motion_transform(),
        appearance,
        cairo::Filter::Good,
    );
    let _ = context.restore();
}

/// Configure `ViewTransform` to map pointer coordinates through the frozen
/// camera pose painted on the canvas.
fn apply_static_preview_transform(
    transform: &mut ViewTransform,
    canvas: ViewTransform,
    layout: CompositionLayout,
    has_canvas: bool,
    static_transform: StaticImageTransform,
) {
    update_canvas_image_transform(transform, canvas, layout, has_canvas);
    transform.scale *= static_transform.zoom.max(0.01);
    transform.static_preview = Some(crate::capture::editor::types::StaticPreviewView {
        transform: static_transform.motion_transform(),
        canvas_width: layout.canvas_width,
        canvas_height: layout.canvas_height,
        image_rect_x: layout.image_rect.x,
        image_rect_y: layout.image_rect.y,
        image_rect_width: layout.image_rect.width,
        image_rect_height: layout.image_rect.height,
        draw_scale: layout.draw_scale,
        canvas_offset_x: canvas.offset_x,
        canvas_offset_y: canvas.offset_y,
        canvas_scale: canvas.scale,
    });
}

fn preview_local_affine(
    t: ViewTransform,
    point: crate::capture::editor::types::Point,
) -> cairo::Matrix {
    use crate::capture::editor::types::Point;
    let origin = t.image_to_view(point);
    let unit_x = t.image_to_view(Point {
        x: point.x + 1.0,
        y: point.y,
    });
    let unit_y = t.image_to_view(Point {
        x: point.x,
        y: point.y + 1.0,
    });
    let a = unit_x.x - origin.x;
    let b = unit_x.y - origin.y;
    let c = unit_y.x - origin.x;
    let d = unit_y.y - origin.y;
    cairo::Matrix::new(
        a,
        b,
        c,
        d,
        origin.x - a * point.x - c * point.y,
        origin.y - b * point.x - d * point.y,
    )
}

fn preview_local_scale(t: ViewTransform, point: crate::capture::editor::types::Point) -> f64 {
    use crate::capture::editor::types::Point;
    let origin = t.image_to_view(point);
    let unit_x = t.image_to_view(Point {
        x: point.x + 1.0,
        y: point.y,
    });
    let unit_y = t.image_to_view(Point {
        x: point.x,
        y: point.y + 1.0,
    });
    let sx = (unit_x.x - origin.x).hypot(unit_x.y - origin.y);
    let sy = (unit_y.x - origin.x).hypot(unit_y.y - origin.y);
    ((sx + sy) * 0.5).max(0.01)
}

fn projected_shadow_color(
    color: crate::capture::editor::types::DrawColor,
) -> crate::capture::editor::types::DrawColor {
    crate::capture::editor::types::DrawColor::new(0.0, 0.0, 0.0, (color.a * 0.35).clamp(0.12, 0.35))
}

fn draw_projected_stroke_path(
    context: &Context,
    points: &[crate::capture::editor::types::Point],
    closed: bool,
    color: crate::capture::editor::types::DrawColor,
    line_width: f64,
) {
    if points.is_empty() {
        return;
    }
    let _ = context.save();
    context.new_path();
    context.move_to(points[0].x, points[0].y);
    for point in points.iter().skip(1) {
        context.line_to(point.x, point.y);
    }
    if closed {
        context.close_path();
    }
    context.set_source_rgba(color.r, color.g, color.b, color.a);
    context.set_line_width(line_width.max(0.5));
    context.set_line_join(cairo::LineJoin::Round);
    context.set_line_cap(cairo::LineCap::Round);
    let _ = context.stroke();
    let _ = context.restore();
}

fn projected_rect_path(
    context: &Context,
    t: ViewTransform,
    rect: crate::capture::editor::types::Rect,
) {
    let corners = [
        (rect.x as f64, rect.y as f64),
        ((rect.x + rect.width) as f64, rect.y as f64),
        ((rect.x + rect.width) as f64, (rect.y + rect.height) as f64),
        (rect.x as f64, (rect.y + rect.height) as f64),
    ]
    .map(|(x, y)| t.image_to_view(crate::capture::editor::types::Point { x, y }));
    context.new_path();
    context.move_to(corners[0].x, corners[0].y);
    for corner in corners.iter().skip(1) {
        context.line_to(corner.x, corner.y);
    }
    context.close_path();
}

fn draw_projected_action(context: &Context, t: ViewTransform, action: &AnnotationAction) {
    use crate::capture::editor::types::{AnnotationAction, Point};
    match action {
        AnnotationAction::Pen {
            points,
            color,
            stroke_size,
        } => {
            if points.len() < 2 {
                return;
            }
            let mid = points[points.len() / 2];
            let projected: Vec<Point> =
                points.iter().map(|point| t.image_to_view(*point)).collect();
            draw_annotation_action(
                context,
                &AnnotationAction::Pen {
                    points: projected,
                    color: *color,
                    stroke_size: stroke_size * preview_local_scale(t, mid),
                },
            );
        }
        AnnotationAction::Highlighter {
            points,
            color,
            stroke_size,
        } => {
            if points.len() < 2 {
                return;
            }
            let mid = points[points.len() / 2];
            let projected: Vec<Point> =
                points.iter().map(|point| t.image_to_view(*point)).collect();
            draw_annotation_action(
                context,
                &AnnotationAction::Highlighter {
                    points: projected,
                    color: *color,
                    stroke_size: stroke_size * preview_local_scale(t, mid),
                },
            );
        }
        AnnotationAction::Line {
            start,
            end,
            color,
            stroke_size,
            shadow,
        } => {
            let mid = Point {
                x: (start.x + end.x) / 2.0,
                y: (start.y + end.y) / 2.0,
            };
            draw_annotation_action(
                context,
                &AnnotationAction::Line {
                    start: t.image_to_view(*start),
                    end: t.image_to_view(*end),
                    color: *color,
                    stroke_size: *stroke_size * preview_local_scale(t, mid),
                    shadow: *shadow,
                },
            );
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
            // Build both wings in image space. Reconstructing the head after
            // projection would keep its angle fixed as the card tilts.
            let Some(geometry) = crate::capture::editor::render::arrow_geometry(
                *start,
                *end,
                *stroke_size,
                *style,
                control_points,
            ) else {
                return;
            };
            let pen = preview_local_affine(t, *end);
            crate::capture::editor::render::draw_shadow_layer(
                context,
                *shadow,
                *color,
                |cr, ink| {
                    let _ = cr.save();
                    cr.new_path();
                    let append = |points: &[Point]| {
                        for (index, point) in points.iter().enumerate() {
                            let p = t.image_to_view(*point);
                            if index == 0 {
                                cr.move_to(p.x, p.y);
                            } else {
                                cr.line_to(p.x, p.y);
                            }
                        }
                    };
                    append(&geometry.body);
                    for head in &geometry.heads {
                        append(head);
                    }
                    // Cairo keeps the constructed path in device space. Transform
                    // the pen separately so round caps follow the tilted surface.
                    cr.transform(pen);
                    cr.set_line_width(geometry.line_width);
                    cr.set_line_join(cairo::LineJoin::Round);
                    cr.set_line_cap(cairo::LineCap::Round);
                    cr.set_source_rgba(ink.r, ink.g, ink.b, ink.a);
                    let _ = cr.stroke();
                    let _ = cr.restore();
                },
            );
        }
        AnnotationAction::Box {
            rect,
            color,
            stroke_size,
            shadow,
        } => {
            let corners = [
                Point {
                    x: rect.x as f64,
                    y: rect.y as f64,
                },
                Point {
                    x: (rect.x + rect.width) as f64,
                    y: rect.y as f64,
                },
                Point {
                    x: (rect.x + rect.width) as f64,
                    y: (rect.y + rect.height) as f64,
                },
                Point {
                    x: rect.x as f64,
                    y: (rect.y + rect.height) as f64,
                },
            ]
            .map(|point| t.image_to_view(point));
            let center = Point {
                x: rect.x as f64 + rect.width as f64 / 2.0,
                y: rect.y as f64 + rect.height as f64 / 2.0,
            };
            let width = stroke_size * preview_local_scale(t, center);
            if *shadow {
                let _ = context.save();
                context.translate(3.0, 3.0);
                draw_projected_stroke_path(
                    context,
                    &corners,
                    true,
                    projected_shadow_color(*color),
                    width,
                );
                let _ = context.restore();
            }
            draw_projected_stroke_path(context, &corners, true, *color, width);
        }
        AnnotationAction::Circle {
            rect,
            color,
            stroke_size,
            shadow,
        } => {
            let cx = rect.x as f64 + rect.width as f64 / 2.0;
            let cy = rect.y as f64 + rect.height as f64 / 2.0;
            let rx = rect.width as f64 / 2.0;
            let ry = rect.height as f64 / 2.0;
            if rx <= 0.5 || ry <= 0.5 {
                return;
            }
            let samples = 64usize;
            let points: Vec<Point> = (0..=samples)
                .map(|index| {
                    let angle = std::f64::consts::TAU * index as f64 / samples as f64;
                    t.image_to_view(Point {
                        x: cx + rx * angle.cos(),
                        y: cy + ry * angle.sin(),
                    })
                })
                .collect();
            let width = stroke_size * preview_local_scale(t, Point { x: cx, y: cy });
            if *shadow {
                let _ = context.save();
                context.translate(3.0, 3.0);
                draw_projected_stroke_path(
                    context,
                    &points,
                    true,
                    projected_shadow_color(*color),
                    width,
                );
                let _ = context.restore();
            }
            draw_projected_stroke_path(context, &points, true, *color, width);
        }
        AnnotationAction::Text { position, .. } | AnnotationAction::Number { position, .. } => {
            let matrix = preview_local_affine(t, *position);
            let _ = context.save();
            context.transform(matrix);
            draw_annotation_action(context, action);
            let _ = context.restore();
        }
        AnnotationAction::Obfuscate { rect, .. } | AnnotationAction::Focus { rect, .. } => {
            // Only drafts reach here; committed effects are in the image.
            projected_rect_path(context, t, *rect);
            context.set_source_rgba(0.18, 0.48, 0.94, 0.18);
            let _ = context.fill_preserve();
            context.set_source_rgba(0.20, 0.56, 0.98, 0.95);
            context.set_line_width(2.0);
            let _ = context.stroke();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_projected_annotations(
    context: &Context,
    t: ViewTransform,
    actions: &[AnnotationAction],
    editing_action_index: Option<usize>,
    draft_action: Option<&AnnotationAction>,
    active_text_bounds: Option<&crate::capture::editor::types::TextEditBounds>,
    active_text_input: Option<&super::super::state::TextInputState>,
    font_family: &str,
    font_size: f64,
    image_width: f64,
    image_height: f64,
    corner_radius: f64,
) {
    use crate::capture::editor::types::Point;
    let _ = context.save();
    context.set_operator(cairo::Operator::Over);
    // Project the rounded source boundary as well as clipping to the stage.
    let radius = (corner_radius * image_width.max(image_height) / 400.0)
        .clamp(0.0, image_width.min(image_height) * 0.5);
    context.new_path();
    for (quadrant, (x, y)) in [
        (image_width - radius, image_height - radius),
        (radius, image_height - radius),
        (radius, radius),
        (image_width - radius, radius),
    ]
    .into_iter()
    .enumerate()
    {
        let steps = if radius > 0.0 { 12 } else { 1 };
        for step in 0..=steps {
            let angle =
                (quadrant as f64 + step as f64 / steps as f64) * std::f64::consts::FRAC_PI_2;
            let p = t.image_to_view(Point {
                x: x + radius * angle.cos(),
                y: y + radius * angle.sin(),
            });
            context.line_to(p.x, p.y);
        }
    }
    context.close_path();
    context.clip();

    for (index, action) in actions.iter().enumerate() {
        if Some(index) == editing_action_index
            || matches!(
                action,
                AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
            )
        {
            continue;
        }
        draw_projected_action(context, t, action);
    }
    if let Some(draft) = draft_action {
        draw_projected_action(context, t, draft);
    }
    if let (Some(bounds), Some(input)) = (active_text_bounds, active_text_input) {
        let anchor = Point {
            x: bounds.rect.x as f64,
            y: bounds.rect.y as f64,
        };
        let matrix = preview_local_affine(t, anchor);
        let _ = context.save();
        context.transform(matrix);
        let font = crate::capture::editor::types::FontSettings {
            family: font_family.to_string(),
            size: font_size,
            style: crate::capture::editor::types::FontStyle::Normal,
            decoration: crate::capture::editor::types::TextDecoration::None,
            alignment: crate::capture::editor::types::TextAlignment::Left,
        };
        draw_active_text_input(
            context,
            bounds,
            &input.text,
            input.cursor_position,
            input.cursor_visible,
            input.color,
            &font,
        );
        let _ = context.restore();
    }
    let _ = context.restore();
}

/// Selection chrome for the transformed preview, drawn in view space so the
/// outline, handles and caret track the projected card.
#[allow(clippy::too_many_arguments)]
fn draw_static_selection_overlay(
    context: &Context,
    t: ViewTransform,
    selected_tool: Tool,
    selected_action: Option<&AnnotationAction>,
    select_resize_handle: Option<crate::capture::editor::types::SelectHandle>,
    active_text_bounds: Option<&crate::capture::editor::types::TextEditBounds>,
    active_text_input: Option<&super::super::state::TextInputState>,
    arrow_editing_controls: bool,
) {
    let _ = context.save();
    context.set_operator(cairo::Operator::Over);
    let project_rect = |context: &Context, rect| projected_rect_path(context, t, rect);
    let draw_handle =
        |context: &Context, center: crate::capture::editor::types::Point, active: bool| {
            let view = t.image_to_view(center);
            context.new_path();
            context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            context.set_line_width(2.0);
            context.arc(
                view.x,
                view.y,
                if active { 6.0 } else { 5.0 },
                0.0,
                std::f64::consts::TAU,
            );
            let _ = context.stroke();
            context.new_path();
            context.set_source_rgba(0.18, 0.47, 0.96, 1.0);
            context.arc(
                view.x,
                view.y,
                if active { 4.5 } else { 3.7 },
                0.0,
                std::f64::consts::TAU,
            );
            let _ = context.fill();
        };

    if let Some(active_bounds) = active_text_bounds {
        project_rect(context, active_bounds.rect);
        context.set_source_rgba(0.18, 0.47, 0.96, 1.0);
        context.set_line_width(1.5);
        let _ = context.stroke();
        for (_, center) in &active_bounds.move_handles {
            draw_handle(context, *center, false);
        }
        if let Some((_, center)) = &active_bounds.resize_handle {
            draw_handle(context, *center, false);
        }
    }

    if let Some(action) = selected_action {
        let show_text_handles = (selected_tool == Tool::Select || selected_tool == Tool::Text)
            && active_text_bounds.is_none();
        if show_text_handles {
            if let AnnotationAction::Text {
                position,
                text,
                font,
                max_width,
                ..
            } = action
            {
                let width =
                    max_width.unwrap_or_else(|| (t.image_width - position.x).max(font.size * 1.8));
                let bounds = text_action_bounds(context, *position, text, font, Some(width));
                project_rect(context, bounds.rect);
                context.set_source_rgba(0.18, 0.47, 0.96, 1.0);
                context.set_line_width(1.5);
                let _ = context.stroke();
                for (_, center) in bounds.move_handles {
                    draw_handle(context, center, false);
                }
                if let Some((_, center)) = bounds.resize_handle {
                    draw_handle(context, center, false);
                }
            }
        }
        let show_selection = matches!(selected_tool, Tool::Select | Tool::Arrow)
            || (matches!(selected_tool, Tool::Box | Tool::Circle)
                && matches!(
                    action,
                    AnnotationAction::Box { .. } | AnnotationAction::Circle { .. }
                ))
            || (selected_tool == Tool::Obfuscate
                && matches!(action, AnnotationAction::Obfuscate { .. }))
            || (selected_tool == Tool::Focus && matches!(action, AnnotationAction::Focus { .. }))
            || (selected_tool == Tool::Number && matches!(action, AnnotationAction::Number { .. }))
            || ((selected_tool == Tool::Text)
                && matches!(action, AnnotationAction::Text { .. })
                && active_text_input.is_none());
        if show_selection
            && !matches!(
                action,
                AnnotationAction::Text { .. }
                    | AnnotationAction::Line { .. }
                    | AnnotationAction::Arrow { .. }
            )
        {
            let selection_padding = if matches!(
                action,
                AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
            ) {
                0.0
            } else {
                selection_hit_padding_for_scale(t.scale)
            };
            if let Some(bounds) = crate::capture::editor::selection::action_bounds_with_padding(
                action,
                selection_padding,
            ) {
                if !matches!(
                    action,
                    AnnotationAction::Box { .. } | AnnotationAction::Circle { .. }
                ) {
                    project_rect(context, bounds);
                    context.set_source_rgba(0.18, 0.47, 0.96, 1.0);
                    context.set_line_width(2.0);
                    let _ = context.stroke();
                }
                let handles = crate::capture::editor::selection::action_resize_handles(action);
                for (handle, center) in handles {
                    draw_handle(context, center, select_resize_handle == Some(handle));
                }
            }
        }
        if let AnnotationAction::Arrow {
            control_points: Some(handles),
            ..
        } = action
        {
            if arrow_editing_controls || matches!(selected_tool, Tool::Arrow | Tool::Select) {
                for center in crate::capture::editor::render::arrow_handle_centres(handles) {
                    draw_handle(context, center, false);
                }
            }
        }
    }

    let _ = context.restore();
}

/// Inputs for installing the canvas `set_draw_func`.
pub(super) struct CanvasDrawInputs<'a> {
    pub state: &'a Arc<Mutex<EditorState>>,
    pub transform: &'a Arc<Mutex<ViewTransform>>,
    pub docked_inset: &'a DockedBarInset,
    pub drawing_area: &'a DrawingArea,
    pub zoom_level: &'a Rc<Cell<f64>>,
    pub preview_pan: super::canvas::PreviewPan,
    pub undo_btn: &'a Button,
    pub redo_btn: &'a Button,
    pub delete_selected_btn: &'a Button,
    pub canvas_padding: i32,
    pub prefers_dark: bool,
    pub caches: &'a CanvasRenderCaches,
    /// The Appearance burst: keeps pointer-rate inspector edits on the cheap
    /// image filter, then repaints once they stop.
    pub interactive_preview: &'a InteractivePreview,
    pub wallpaper_cache: &'a Rc<RefCell<HashMap<PathBuf, ImageSurface>>>,
    /// The Studio preview mark's licence cache, shared with the retry paths
    /// that follow an activation.
    pub studio_mark: &'a StudioMark,
    /// The shared Motion runtime; its `background_surface` is where the
    /// Appearance inspector already decoded the selected wallpaper.
    pub motion_runtime: &'a Rc<RefCell<MotionRuntime>>,
}

/// Install the canvas draw function. Releases `EditorState` before Cairo work.
pub(super) fn install_canvas_draw_func(input: CanvasDrawInputs<'_>) {
    let CanvasDrawInputs {
        state,
        transform,
        docked_inset,
        drawing_area,
        zoom_level,
        preview_pan,
        undo_btn,
        redo_btn,
        delete_selected_btn,
        canvas_padding,
        prefers_dark,
        caches,
        interactive_preview,
        wallpaper_cache,
        motion_runtime,
        studio_mark,
    } = input;

    let state_draw = state.clone();
    let transform_draw = transform.clone();
    let docked_inset_draw = docked_inset.clone();
    let zoom_level_draw = zoom_level.clone();
    let undo_btn_draw = undo_btn.clone();
    let redo_btn_draw = redo_btn.clone();
    let delete_selected_btn_draw = delete_selected_btn.clone();
    let working_surface = caches.working_surface.clone();
    let working_revision = caches.working_revision.clone();
    let static_card_base = caches.static_card_base.clone();
    let static_scene_base = caches.static_scene_base.clone();
    let background_surface = caches.background_surface.clone();
    let background_signature_cache = caches.background_signature.clone();
    let background_edge = caches.background_edge.clone();
    let base_layer = caches.base_layer.clone();
    let drag_frame = caches.drag_frame.clone();
    let canvas_padding_draw = canvas_padding as f64;
    let interactive_preview = interactive_preview.clone();
    let wallpaper_cache = wallpaper_cache.clone();
    let motion_runtime = motion_runtime.clone();
    let studio_mark_draw = studio_mark.clone();
    studio_mark::install_refresh(drawing_area, state.clone(), studio_mark.clone());
    drawing_area.set_draw_func(move |widget, context, width, height| {
        // Appearance edits live in the Motion history, so the toolbar's Undo has
        // to stay reachable while the still's own stack is empty. Read it before
        // taking the state lock to keep one borrow order.
        let (motion_can_undo, motion_can_redo) = motion_runtime
            .try_borrow()
            .map(|runtime| runtime.motion_history_availability())
            .unwrap_or((false, false));
        // IMPORTANT: do not hold the state mutex while performing cairo drawing.
        // The async effects pipeline also locks this mutex on the GTK thread to apply results;
        // holding it here can cause UI stalls/deadlocks.
        let (
            can_undo,
            can_redo,
            can_delete,
            working_image,
            working_image_revision,
            static_image_transform,
            actions,
            actions_len,
            cache_drag,
            live_action,
            draft_action,
            background_style,
            background_padding,
            background_aspect_ratio,
            background_insert,
            background_alignment,
            shadow_opacity,
            shadow_blur,
            shadow_offset_x,
            shadow_offset_y,
            background_corner_radius,
            background_noise,
            background_blur,
            border_thickness,
            border_color,
            frame_style,
            selected_tool,
            crop_rect,
            selected_action,
            select_resize_handle,
            active_text_bounds,
            active_text_input,
            active_text_drag_handle,
            text_font_family,
            text_size,
            hovered_text_action_index,
            arrow_editing_controls,
            interactive_frame,
            studio_style,
        ) = {
            let st = state_draw.lock().unwrap();
            let (can_undo, can_redo) = st.history_availability();
            // Only lift the top vector: earlier objects must stay behind
            // subsequent annotations, and effects live in the working image.
            let live_action = st.selected_action_index.filter(|&index| {
                index + 1 == st.actions.len()
                    && !EditorState::action_requires_effect_rebuild(&st.actions[index])
                    && (st.select_drag_anchor.is_some() || st.arrow_control_dragging.is_some())
                    && st.active_text_input.is_none()
            });
            let cache_drag = live_action.is_some()
                || (st.drag_start.is_some()
                    && matches!(
                        st.selected_tool,
                        Tool::Pen
                            | Tool::Highlighter
                            | Tool::Arrow
                            | Tool::Line
                            | Tool::Box
                            | Tool::Circle
                            | Tool::Focus
                            | Tool::Obfuscate
                    )
                    && st.select_drag_anchor.is_none()
                    && st.arrow_control_dragging.is_none()
                    && !st.auto_expand_canvas);
            (
                can_undo,
                can_redo,
                st.can_remove_selected_action(),
                Arc::clone(&st.working_image),
                st.working_image_revision,
                st.static_image_transform,
                if cache_drag {
                    Vec::new()
                } else {
                    st.actions.clone()
                },
                st.actions.len(),
                cache_drag,
                live_action,
                st.draft_action(),
                st.background_style.clone(),
                st.background_padding,
                st.background_aspect_ratio,
                st.background_insert,
                st.background_alignment,
                st.shadow_opacity,
                st.shadow_blur,
                st.shadow_offset_x,
                st.shadow_offset_y,
                st.background_corner_radius,
                st.background_noise,
                st.background_blur,
                st.border_thickness,
                st.border_color,
                st.frame_style,
                st.selected_tool,
                st.crop_rect,
                st.selected_action().cloned(),
                st.select_resize_handle,
                st.active_text_bounds.clone(),
                st.active_text_input.clone(),
                st.active_text_drag_handle.clone(),
                st.text_font_family.clone(),
                st.text_pixel_size(),
                st.hovered_text_action_index,
                st.arrow_editing_controls,
                // A drag or draft is repainting at pointer rate: that frame has to
                // stay cheap, so it cannot use the quality image resample. An
                // Appearance burst (a stop drag, a slider, a preset click) is
                // the same kind of frame even though no canvas drag is running.
                st.select_drag_anchor.is_some()
                    || st.drag_start.is_some()
                    || st.active_text_is_dragging
                    || st.arrow_control_dragging.is_some()
                    || interactive_preview.active(),
                // The Studio preview mark is due for this document. The check is
                // arithmetic, so it stays under the same lock as the rest.
                st.needs_studio_preview_mark(),
            )
        };

        undo_btn_draw.set_sensitive(can_undo || motion_can_undo);
        redo_btn_draw.set_sensitive(can_redo || motion_can_redo);
        delete_selected_btn_draw.set_sensitive(can_delete);

        let image_width = working_image.width() as f64;
        let image_height = working_image.height() as f64;
        let preview_transform = static_image_transform;
        let transform_active = !preview_transform.is_identity();

        let has_background = background_style != BackgroundStyle::None;
        // Frame styles (Retro window, outside borders) need canvas beyond the
        // bare screenshot even with no wallpaper, on a transparent surround.
        let frame_without_background =
            !has_background && frame_needs_canvas(frame_style, border_thickness);
        // The composition owns the canvas for every fill. With no fill it is a
        // transparent canvas: a 4:3 (or chosen) stage around the screenshot,
        // rounded and framed like a filled one. Only the explicit Original
        // canvas at 0px padding, zero insert and a zero radius collapses back
        // to the bare screenshot.
        let layout = BackgroundComposition::new(image_width, image_height)
            .with_style(background_style.clone())
            .with_padding(background_padding)
            .with_shadow_profile(
                shadow_opacity,
                shadow_blur,
                shadow_offset_x,
                shadow_offset_y,
            )
            .with_insert(background_insert)
            .with_alignment(background_alignment)
            .with_corner_radius(background_corner_radius)
            .with_aspect_ratio(background_aspect_ratio)
            .with_frame_style(frame_style)
            .with_frame_border_thickness(border_thickness)
            .compute();
        let transparent_canvas = !has_background
            && !frame_without_background
            && ((layout.canvas_width - image_width).abs() > 0.5
                || (layout.canvas_height - image_height).abs() > 0.5
                || (layout.draw_scale - 1.0).abs() > 0.001
                || layout.image_rect.x.abs() > 0.5
                || layout.image_rect.y.abs() > 0.5
                || layout.shadow.is_some()
                || background_corner_radius > 0.0);
        let has_canvas = has_background || frame_without_background || transparent_canvas;
        let virtual_w = layout.canvas_width;
        let virtual_h = layout.canvas_height;
        let draw_scale_factor = layout.draw_scale;
        let background_scale_factor = layout.scale_factor;
        let background_layout = Some(layout);

        // Docked tool bars reserve real space: the image is drawn below them so a
        // bar can never sit on top of the canvas (see `DockedBarInset`).
        let toolbar_clearance =
            f64::from(ui_px_i(EDITOR_TOP_CHROME_HEIGHT)) + docked_inset_draw.px();
        let top_pad = canvas_padding_draw + toolbar_clearance;
        let side_pad = canvas_padding_draw;
        let (overflow_left, overflow_top, overflow_right, overflow_bottom) = (0.0, 0.0, 0.0, 0.0);

        let view_width = (width as f64 - side_pad * 2.0 - overflow_left - overflow_right).max(1.0);
        let view_height =
            (height as f64 - top_pad - side_pad - overflow_top - overflow_bottom).max(1.0);

        let zoom = zoom_level_draw.get().max(0.1);
        let fit = (view_width / virtual_w)
            .min(view_height / virtual_h)
            .min(1.0);
        let scale = fit * zoom;
        let frame_w = virtual_w * fit * zoom.min(1.0);
        let frame_h = virtual_h * fit * zoom.min(1.0);
        let frame_x = side_pad + super::canvas::centred_viewport_x(frame_w, view_width, 0.0);
        let frame_y =
            super::canvas::centred_canvas_top(f64::from(height), frame_h, top_pad, side_pad);
        let (canvas_offset_x, canvas_offset_y) =
            preview_pan.place((frame_x, frame_y, frame_w, frame_h), zoom);
        if zoom > 1.0 {
            // Keep the workspace stationary, including when the cached base is blitted.
            draw_canvas_checkerboard_background(context, width, height, None, !prefers_dark);
            context.rectangle(frame_x, frame_y, frame_w, frame_h);
            context.clip();
        }
        let mut t = ViewTransform {
            scale,
            offset_x: canvas_offset_x,
            offset_y: canvas_offset_y,
            image_width,
            image_height,
            has_background: has_canvas,
            canvas_offset_x,
            canvas_offset_y,
            canvas_scale: scale,
            canvas_width: virtual_w,
            canvas_height: virtual_h,
            image_rect_x: 0.0,
            image_rect_y: 0.0,
            canvas_draw_scale: draw_scale_factor,
            static_preview: None,
        };

        let canvas_t = t;

        // The rectangle the background fill covers is the static scene, the
        // same rectangle the Motion stage bounds the card in. Cast light
        // shade it in both passes.
        let scene_stage = MotionStage::rect_at(
            canvas_t.offset_x,
            canvas_t.offset_y,
            virtual_w * canvas_t.scale,
            virtual_h * canvas_t.scale,
        );

        // The shared watermark sits on the composition, above annotations and
        // independently of the image transform, just as it does in export.
        let paint_watermark = |context: &Context| {
            if selected_tool == Tool::Crop {
                return;
            }
            if let Ok(runtime) = motion_runtime.try_borrow() {
                if runtime.motion.watermark.enabled {
                    super::motion_render::paint_canvas_watermark(
                        context,
                        scene_stage,
                        &runtime.motion.watermark,
                        runtime.watermark_surface.as_ref(),
                    );
                }
            }
        };

        // The Studio preview mark, in widget pixels: the whole composition, the
        // card as the frame last placed it, and the drawing area. It is skipped
        // while cropping.
        let studio_canvas = ScreenRect {
            x: canvas_t.offset_x,
            y: canvas_t.offset_y,
            width: virtual_w * canvas_t.scale,
            height: virtual_h * canvas_t.scale,
        };
        let studio_visible = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: f64::from(width),
            height: f64::from(height),
        };
        let paint_studio_mark = |context: &Context, card: ViewTransform| {
            if selected_tool == Tool::Crop {
                return;
            }
            let card = ScreenRect {
                x: card.offset_x,
                y: card.offset_y,
                width: image_width * card.scale,
                height: image_height * card.scale,
            };
            studio_mark_draw.paint(
                context,
                studio_style,
                &working_image,
                studio_canvas,
                card,
                studio_visible,
            );
        };

        // The image transform is fixed by the layout before anything is
        // painted, so the base layer below can come from a cache.
        if let Some(layout) = background_layout {
            update_canvas_image_transform(&mut t, canvas_t, layout, has_canvas);
        }
        let base_t = t;

        // Everything under the annotations: checkerboard, fill, grain, card
        // shadow, the screenshot and its frame. `interactive` paints with the
        // cheap filters; `fill_only` stops after the fill for the transformed
        // card preview. Returns false when a wallpaper is still decoding, so
        // the frame is not cached with a blank background.
        let paint_base = |context: &Context, interactive: bool, fill_only: bool| -> bool {
            let t = base_t;
            let mut resolved = true;
            // Quality filter while the canvas rests, cheap one while a drag or draft is
            // repainting at pointer rate (see `editor_interactive_image_filter`).
            let pick_image_filter = |scale: f64| {
                if interactive {
                    crate::capture::editor::render::editor_interactive_image_filter()
                } else {
                    crate::capture::editor::render::editor_image_filter_for_scale(scale)
                }
            };

            context.set_operator(cairo::Operator::Source);
            draw_canvas_checkerboard_background(context, width, height, None, !prefers_dark);

            if !has_background && has_canvas {
                // The same checkerboard sits inside and outside the scene, so
                // mark the transparent output frame the way the Motion preview
                // does: a faint white lift and a hairline edge on the scene.
                context.set_operator(cairo::Operator::Over);
                let scene_x = canvas_t.offset_x;
                let scene_y = canvas_t.offset_y;
                let scene_w = virtual_w * canvas_t.scale;
                let scene_h = virtual_h * canvas_t.scale;
                let _ = context.save();
                context.new_path();
                crate::capture::editor::render::rounded_rect_path(
                    context,
                    scene_x,
                    scene_y,
                    scene_w,
                    scene_h,
                    super::motion_render::PREVIEW_CANVAS_RADIUS,
                );
                context.clip();
                context.set_source_rgba(1.0, 1.0, 1.0, 0.025);
                let _ = context.paint();
                let _ = context.restore();
                context.set_source_rgba(1.0, 1.0, 1.0, 0.20);
                context.set_line_width(1.0);
                context.new_path();
                crate::capture::editor::render::rounded_rect_path(
                    context,
                    scene_x + 0.5,
                    scene_y + 0.5,
                    scene_w - 1.0,
                    scene_h - 1.0,
                    super::motion_render::PREVIEW_CANVAS_RADIUS,
                );
                let _ = context.stroke();
            }

            if has_canvas {
                context.set_operator(cairo::Operator::Over);
                // Wallpaper fill only exists with a background; frame-only mode
                // keeps the checkerboard surround and just adds the window.
                if has_background {
                    let current_style = background_style.clone();
                    // Pixels the Motion runtime already decoded for this wallpaper.
                    // Reusing them keeps a multi-megapixel decode off the UI thread;
                    // carrying which pixels they are in the signature means a landed
                    // full-size decode replaces the cached thumbnail instead of
                    // leaving it stretched (and blurred) over the whole canvas.
                    let motion_wallpaper = match &current_style {
                        BackgroundStyle::Wallpaper(path) => {
                            let runtime = motion_runtime.borrow();
                            let is_selected = runtime.background_surface_path.as_deref()
                                == Some(path.to_string_lossy().as_ref());
                            is_selected
                                .then(|| {
                                    runtime.background_surface.clone().map(|surface| {
                                        (surface, runtime.background_surface_is_preview)
                                    })
                                })
                                .flatten()
                        }
                        _ => None,
                    };
                    // A live point-gradient drag rasters the fill small; carrying
                    // that in the signature makes the release rebuild the full-size
                    // surface instead of leaving the reduced one stretched in place.
                    let gradient_drag_reduced = match &current_style {
                        // A pause mid-drag can bake the annotation base. That
                        // longer-lived cache must never contain a draft raster.
                        BackgroundStyle::Gradient(gradient) if interactive => {
                            gradient.kind == crate::recording::editor::model::GradientKind::Points
                                && motion_runtime
                                    .try_borrow()
                                    .map(|runtime| runtime.gradient_drag_active)
                                    .unwrap_or(false)
                        }
                        _ => false,
                    };
                    let current_background_signature = (
                        current_style.clone(),
                        if matches!(current_style, BackgroundStyle::Blurred(_)) {
                            Some(working_image_revision)
                        } else {
                            None
                        },
                        background_blur.to_bits(),
                        motion_wallpaper.as_ref().map(|(surface, is_preview)| {
                            (*is_preview, surface.width(), surface.height())
                        }),
                        gradient_drag_reduced,
                    );
                    // The blur is baked into the cached surface, so the working
                    // resolution only has to satisfy what the canvas shows on screen.
                    // It is also the one expensive step here: the box blur costs
                    // O(pixels) and the fill is then upscaled across the canvas, so
                    // the preview bounds it rather than paying the export's
                    // full-resolution cost on every edit. The burst bakes a small
                    // one; the resting frame a crisper one.
                    let canvas_edge = virtual_w * canvas_t.scale;
                    let blur_work_edge = if interactive {
                        canvas_edge.clamp(96.0, 128.0)
                    } else {
                        canvas_edge.clamp(256.0, 512.0)
                    };
                    let needs_background_surface = !matches!(
                        current_style,
                        BackgroundStyle::None | BackgroundStyle::PlainColor(_)
                    );
                    // A burst may bake the blur smaller than the resting frame needs;
                    // the burst-tail repaint upgrades it. But a surface already crisp
                    // enough for this frame is never rebuilt, so dragging a control
                    // that does not touch the blur (padding, radius, noise) costs
                    // nothing here.
                    let background_edge_draw = background_edge.clone();
                    let blur_upgrade = needs_background_surface
                        && blur_work_edge > background_edge_draw.get() + 0.5;
                    // Edge the surface we are about to build actually ends up at:
                    // the source's own long edge caps the blur, and a zero blur
                    // keeps the source as-is (full resolution, nothing to upgrade).
                    let edge_for = |source: &ImageSurface| -> f64 {
                        if background_blur <= 0.001 {
                            f64::INFINITY
                        } else {
                            blur_work_edge.min(f64::from(source.width().max(source.height())))
                        }
                    };
                    let mut built_edge = background_edge_draw.get();
                    let mut bg_cache = background_surface.borrow_mut();
                    let mut bg_signature_cache = background_signature_cache.borrow_mut();

                    if bg_signature_cache.as_ref() != Some(&current_background_signature)
                        || (needs_background_surface && bg_cache.is_none())
                        || blur_upgrade
                    {
                        // A Wallpaper whose pixels are not decoded yet keeps the
                        // previous surface and leaves the signature stale, so the next
                        // draw retries instead of caching a blank background.
                        let mut background_resolved = true;
                        if let BackgroundStyle::Gradient(gradient) = &current_style {
                            // Rasterize the shared spec, then blur it like any
                            // other fill. The fill covers the whole scene, so the
                            // raster takes the scene's aspect and the paint below
                            // stretches it across the canvas. A stop drag
                            // rasterizes the same aspect at the drag cap; the
                            // signature rebuilds the full preview size on release.
                            let aspect = virtual_h / virtual_w.max(1.0);
                            let height = ((f64::from(GRADIENT_PREVIEW_WIDTH) * aspect).round()
                                as u32)
                                .clamp(1, 960);
                            let (raster_w, raster_h) = if gradient_drag_reduced {
                                super::motion_render::gradient_raster_size(
                                    GRADIENT_PREVIEW_WIDTH,
                                    height,
                                    super::motion_render::LIVE_GRADIENT_RASTER_MAX_EDGE,
                                )
                            } else {
                                (GRADIENT_PREVIEW_WIDTH, height)
                            };
                            let surface =
                                bitmap_to_surface(&render_gradient(gradient, raster_w, raster_h));
                            *bg_cache = Some(blurred_preview_background(
                                &surface,
                                background_blur,
                                virtual_w,
                                blur_work_edge,
                            ));
                            built_edge = edge_for(&surface);
                        } else if let BackgroundStyle::Wallpaper(path) = &current_style {
                            // The Appearance inspector decoded this wallpaper for its
                            // own preview; reuse those pixels rather than running a
                            // multi-megapixel JPEG decode on the UI thread. Its
                            // thumbnail paints immediately and the signature above
                            // rebuilds once the full decode lands.
                            if let Some((surface, _)) = motion_wallpaper.as_ref() {
                                *bg_cache = Some(blurred_preview_background(
                                    surface,
                                    background_blur,
                                    virtual_w,
                                    blur_work_edge,
                                ));
                                built_edge = edge_for(surface);
                            } else if let Some(surface) = wallpaper_cache.borrow().get(path) {
                                *bg_cache = Some(blurred_preview_background(
                                    surface,
                                    background_blur,
                                    virtual_w,
                                    blur_work_edge,
                                ));
                                built_edge = edge_for(surface);
                            } else {
                                // Still decoding off-thread; it queues a redraw when it
                                // lands. ponytail: never sync-decode on the UI thread.
                                background_resolved = false;
                            }
                        } else if let BackgroundStyle::PlainColor(_color) = &current_style {
                            *bg_cache = None;
                            built_edge = f64::INFINITY;
                        } else if let BackgroundStyle::Blurred(blur_idx) = &current_style {
                            let (bw, bh) = working_image.dimensions();

                            // Optimization: Downsample for background blur to save CPU.
                            // For very long webpage screenshots, resize directly from the
                            // source image to avoid cloning the full-size buffer first.
                            let max_dim = 800u32;
                            let mut blurred_bg = if bw > max_dim || bh > max_dim {
                                let scale = max_dim as f64 / (bw.max(bh) as f64);
                                image::imageops::resize(
                                    &*working_image,
                                    (bw as f64 * scale) as u32,
                                    (bh as f64 * scale) as u32,
                                    image::imageops::FilterType::Triangle,
                                )
                            } else {
                                (*working_image).clone()
                            };

                            let (nbw, nbh) = blurred_bg.dimensions();
                            // The style picks the base level; the Appearance slider
                            // adds to it, in canvas pixels converted to this working
                            // image.
                            let blur_radius = match blur_idx {
                                0 => 10.0,
                                1 => 35.0,
                                2 => 80.0,
                                _ => 20.0,
                            } + background_blur.clamp(0.0, 1.0)
                                * BACKGROUND_BLUR_MAX_RADIUS
                                * (nbw as f64 / virtual_w.max(1.0));
                            crate::capture::editor::render::apply_blur_rect(
                                &mut blurred_bg,
                                Rect {
                                    x: 0,
                                    y: 0,
                                    width: nbw as i32,
                                    height: nbh as i32,
                                },
                                blur_radius,
                                false,
                            );
                            *bg_cache = rgba_image_to_surface(&blurred_bg);
                            // The screenshot blur is not tiered; treat it as crisp.
                            built_edge = f64::INFINITY;
                        }
                        if background_resolved {
                            *bg_signature_cache = Some(current_background_signature);
                            background_edge_draw.set(built_edge);
                        } else {
                            resolved = false;
                        }
                    }

                    if let Some(surface) = bg_cache.as_ref() {
                        let _ = context.save();
                        let sw = surface.width() as f64;
                        let sh = surface.height() as f64;
                        context.translate(canvas_t.offset_x, canvas_t.offset_y);
                        context.scale(
                            (virtual_w * canvas_t.scale) / sw,
                            (virtual_h * canvas_t.scale) / sh,
                        );
                        context.set_source_surface(surface, 0.0, 0.0).unwrap();
                        if gradient_drag_reduced {
                            context.source().set_filter(cairo::Filter::Bilinear);
                            context.source().set_extend(cairo::Extend::Pad);
                        } else {
                            context
                                .source()
                                .set_filter(pick_image_filter(canvas_t.scale));
                        }
                        let _ = context.paint();
                        let _ = context.restore();
                    } else if let BackgroundStyle::PlainColor(color) = &current_style {
                        context.set_source_rgba(color.r, color.g, color.b, color.a);
                        context.rectangle(
                            canvas_t.offset_x,
                            canvas_t.offset_y,
                            virtual_w * canvas_t.scale,
                            virtual_h * canvas_t.scale,
                        );
                        let _ = context.fill();
                    }
                }

                // Background grain belongs to the fill, so it lands under the card,
                // its backings, and its shadow: the screenshot stays clean while the
                // fill reads as film grain, matching the Motion preview and export.
                if has_background {
                    paint_background_noise(
                        context,
                        canvas_t.offset_x,
                        canvas_t.offset_y,
                        virtual_w * canvas_t.scale,
                        virtual_h * canvas_t.scale,
                        background_noise,
                    );
                }

                if fill_only {
                    return resolved;
                }

                if let Some(layout) = background_layout.as_ref() {
                    // Stack presets: flat backing sheets behind the card, offset
                    // up-left like stacked prints. Farthest sheet first.
                    {
                        let spec = frame_style.spec();
                        let backings = [spec.backing1, spec.backing2];
                        if backings.iter().any(|b| b.is_some()) {
                            let bw = image_width * t.scale;
                            let bh = image_height * t.scale;
                            let br = background_corner_radius * background_scale_factor * t.scale;
                            // Backing offsets are fixed canvas px (same at any image
                            // size); canvas px -> view px via the canvas scale.
                            let unit = canvas_t.scale;
                            for backing in backings.into_iter().flatten() {
                                if bw <= 1.0 || bh <= 1.0 {
                                    continue;
                                }
                                // Center-pivot sheets fan diagonally (Stack);
                                // the rest pivot at the hidden bottom-right corner
                                // and fan top-left (Stack2).
                                let _ = context.save();
                                if backing.center_pivot {
                                    context.translate(
                                        t.offset_x + bw / 2.0 + backing.offset_x * unit,
                                        t.offset_y + bh / 2.0 + backing.offset_y * unit,
                                    );
                                    context.rotate(backing.rotation_deg.to_radians());
                                    context.translate(-bw / 2.0, -bh / 2.0);
                                } else {
                                    context.translate(
                                        t.offset_x + backing.offset_x * unit + bw,
                                        t.offset_y + backing.offset_y * unit + bh,
                                    );
                                    context.rotate(backing.rotation_deg.to_radians());
                                    context.translate(-bw, -bh);
                                }
                                draw_rounded_rect_path(context, bw, bh, br.max(0.0), 0.0);
                                let color = backing.color;
                                context.set_source_rgba(color.r, color.g, color.b, color.a);
                                let _ = context.fill();
                                let _ = context.restore();
                            }
                        }
                    }

                    if layout.shadow.is_some() {
                        // The model resolves blur and travel in source pixels.
                        // Project them with the same scale as the card corners.
                        let card_w = image_width * t.scale;
                        let card_h = image_height * t.scale;
                        let corners = [
                            (t.offset_x, t.offset_y),
                            (t.offset_x + card_w, t.offset_y),
                            (t.offset_x + card_w, t.offset_y + card_h),
                            (t.offset_x, t.offset_y + card_h),
                        ];
                        paint_card_shadow(
                            context,
                            scene_stage,
                            corners,
                            background_corner_radius * background_scale_factor * t.scale,
                            shadow_opacity,
                            shadow_blur * t.scale,
                            (shadow_offset_x * t.scale, shadow_offset_y * t.scale),
                            interactive,
                        );
                    }
                }

                let rect_w = image_width * t.scale;
                let rect_h = image_height * t.scale;
                let corner_r = background_corner_radius * background_scale_factor * t.scale;
                if frame_has_attached_border(frame_style) && !frame_style.spec().inset_border {
                    paint_attached_frame_border(
                        context,
                        &FloatRect {
                            x: t.offset_x,
                            y: t.offset_y,
                            width: rect_w,
                            height: rect_h,
                        },
                        corner_r,
                        border_thickness * background_scale_factor * t.scale,
                        border_color,
                        false,
                    );
                }
                if crate::capture::editor::render::frame_needs_underlay(
                    frame_style,
                    border_thickness,
                ) {
                    crate::capture::editor::render::paint_frame_underlay(
                        context,
                        &FloatRect {
                            x: t.offset_x,
                            y: t.offset_y,
                            width: rect_w,
                            height: rect_h,
                        },
                        corner_r,
                        border_thickness * background_scale_factor * t.scale,
                        border_color,
                    );
                }

                let _ = context.save();
                context.translate(t.offset_x, t.offset_y);
                draw_rounded_rect_path(context, rect_w, rect_h, corner_r, 0.0);
                context.clip();
                context.translate(-t.offset_x, -t.offset_y);
            }
            if fill_only {
                return resolved;
            }
            context.set_operator(cairo::Operator::Over);

            let _ = context.save();
            context.translate(t.offset_x, t.offset_y);
            context.scale(t.scale, t.scale);

            if working_revision.get() != working_image_revision
                || working_surface.borrow().is_none()
            {
                *working_surface.borrow_mut() = rgba_image_to_surface(&working_image);
                working_revision.set(working_image_revision);
            }

            if let Some(surface) = working_surface.borrow().as_ref() {
                crate::capture::editor::render::paint_surface_with_filter(
                    context,
                    surface,
                    0.0,
                    0.0,
                    pick_image_filter(t.scale),
                );
            } else {
                draw_rgba_to_context(context, &working_image);
            }
            let _ = context.restore();

            // Annotations paint above the background/wallpaper (not clipped to the
            // screenshot rounded rect) so text/shapes placed on the padding stay
            // visible instead of slipping underneath the wallpaper. Same for a
            // frameless surround: annotations sit above the window and border.
            if has_canvas {
                let _ = context.restore();
            }

            // Frame style preset: outside border drawn *around* the screenshot on
            // top of any background/wallpaper, below the annotations. The stroke is
            // centered on an expanded path so the inner edge aligns with the image
            // edge and the outer edge carries the radius outward.
            {
                let bw = image_width * t.scale;
                let bh = image_height * t.scale;
                let br = background_corner_radius * background_scale_factor * t.scale;
                let unit = background_scale_factor * t.scale;
                let spec = frame_style.spec();
                if let Some(liquid) = crate::capture::editor::render::LiquidFrame::resolve(
                    frame_style,
                    border_thickness,
                    unit,
                ) {
                    // Glass presets: blended bands instead of flat strokes.
                    let path = |path_context: &cairo::Context, expand: f64| {
                        crate::capture::editor::render::rounded_rect_path(
                            path_context,
                            t.offset_x - expand,
                            t.offset_y - expand,
                            bw + expand * 2.0,
                            bh + expand * 2.0,
                            if br <= 0.0 { 0.0 } else { br + expand },
                        );
                    };
                    liquid.paint(context, t.offset_y, t.offset_y + bh, path);
                } else {
                    // Inset borders paint fully inside the image edge.
                    if spec.inset_border && border_thickness > 0.0 {
                        let lw = (border_thickness * unit).max(0.0);
                        let card = FloatRect {
                            x: t.offset_x,
                            y: t.offset_y,
                            width: bw,
                            height: bh,
                        };
                        let radius = if has_canvas { br } else { 0.0 };
                        paint_attached_frame_border(context, &card, radius, lw, border_color, true);
                        crate::capture::editor::render::paint_inset_inner_line(
                            context,
                            &card,
                            radius,
                            lw,
                            unit,
                            frame_style,
                        );
                    }
                    let mut expand = 0.0;
                    let stroke_outside = |thickness: f64,
                                          radius: f64,
                                          r: f64,
                                          g: f64,
                                          b: f64,
                                          a: f64,
                                          extra: f64| {
                        let lw = (thickness * unit).max(0.0);
                        if lw <= 0.01 {
                            return extra;
                        }
                        let e = extra + lw / 2.0;
                        if bw + e * 2.0 <= 1.0 || bh + e * 2.0 <= 1.0 {
                            return extra;
                        }
                        let _ = context.save();
                        context.translate(t.offset_x - e, t.offset_y - e);
                        // A zero radius stays a sharp mitered frame: the expanded
                        // path must not inherit half the line width as rounding.
                        let path_radius = if radius <= 0.0 { 0.0 } else { radius + e };
                        draw_rounded_rect_path(
                            context,
                            bw + e * 2.0,
                            bh + e * 2.0,
                            path_radius,
                            0.0,
                        );
                        context.set_source_rgba(r, g, b, a);
                        context.set_line_width(lw);
                        let _ = context.stroke();
                        let _ = context.restore();
                        extra + lw
                    };
                    if border_thickness > 0.0
                        && !spec.inset_border
                        && !frame_has_attached_border(frame_style)
                    {
                        expand = stroke_outside(
                            border_thickness,
                            br,
                            border_color.r,
                            border_color.g,
                            border_color.b,
                            border_color.a,
                            expand,
                        );
                    }
                    for outer in [spec.outer1, spec.outer2].into_iter().flatten() {
                        // Preset main border already applied via border_* fields;
                        // only paint accent strokes that extend beyond it.
                        let main_matches = (outer.thickness - spec.border_thickness).abs()
                            < f64::EPSILON
                            && outer.gap == 0.0;
                        if main_matches {
                            continue;
                        }
                        expand += outer.gap * unit;
                        expand = stroke_outside(
                            outer.thickness,
                            br,
                            outer.color.r,
                            outer.color.g,
                            outer.color.b,
                            outer.color.a,
                            expand,
                        );
                    }
                }
            }
            resolved
        };

        // Round the scene on the checkerboard in the editor preview. The card
        // and its annotations take the same clip, so neither reaches the
        // corners the base leaves transparent.
        let clip_static_scene = |context: &Context| {
            if !has_canvas && !transform_active {
                return;
            }
            context.new_path();
            crate::capture::editor::render::rounded_rect_path(
                context,
                canvas_t.offset_x,
                canvas_t.offset_y,
                virtual_w * canvas_t.scale,
                virtual_h * canvas_t.scale,
                super::motion_render::PREVIEW_CANVAS_RADIUS,
            );
            context.clip();
        };

        let paint_base_inner = paint_base;
        let paint_base = |context: &Context, interactive: bool, fill_only: bool| -> bool {
            if !has_canvas {
                return paint_base_inner(context, interactive, fill_only);
            }
            context.set_operator(cairo::Operator::Source);
            draw_canvas_checkerboard_background(context, width, height, None, !prefers_dark);
            let _ = context.save();
            clip_static_scene(context);
            let resolved = paint_base_inner(context, interactive, fill_only);
            let _ = context.restore();
            resolved
        };

        if !cache_drag {
            *drag_frame.borrow_mut() = None;
        }
        if transform_active {
            let layout = card_composition(
                background_layout,
                image_width,
                image_height,
                background_alignment,
                background_corner_radius,
                background_aspect_ratio,
                frame_style,
                border_thickness,
            );
            let layout = preview_layout_for_tool(layout, preview_transform, selected_tool);
            let layout = if selected_tool != Tool::Crop {
                let appearance = super::motion_render::static_card_appearance(
                    background_corner_radius,
                    frame_style,
                    border_thickness,
                    [0.0; 4],
                    shadow_opacity,
                    shadow_blur,
                    (shadow_offset_x, shadow_offset_y),
                );
                let reach = super::motion_render::static_card_reach(
                    &layout,
                    &appearance,
                    image_width.max(1.0) as u32,
                );
                super::motion_render::fit_tilted_static_layout(
                    layout,
                    preview_transform.motion_transform(),
                    reach,
                )
            } else {
                layout
            };
            apply_static_preview_transform(&mut t, canvas_t, layout, has_canvas, preview_transform);
            let quick_effect = interactive_preview.active()
                && matches!(
                    selected_action.as_ref(),
                    Some(AnnotationAction::Focus { .. } | AnnotationAction::Obfuscate { .. })
                );
            let device_scale = context
                .target()
                .device_scale()
                .0
                .max(context.target().device_scale().1)
                .max(f64::from(widget.scale_factor()))
                .max(1.0);
            let target_edge = (image_width.max(image_height) * canvas_t.scale * device_scale * 1.15)
                .clamp(256.0, 2048.0)
                .round() as i32;
            let editing_action_index = active_text_input
                .as_ref()
                .and_then(|input| input.editing_action_index);

            // Everything under the annotations (checkerboard, background fill
            // and the warped card) is cached at widget resolution. Merely
            // editing annotations then blits this base and projects the
            // annotation vectors over it, so dragging an arrow handle never
            // re-warps the whole screenshot.
            let scene_key = BaseKey {
                size: (width, height),
                device_scale,
                prefers_dark,
                working_revision: working_image_revision,
                background_style: background_style.clone(),
                background_resolution: background_resolution(
                    &background_style,
                    &motion_runtime,
                    &wallpaper_cache,
                ),
                background_padding,
                background_aspect_ratio,
                background_insert,
                background_alignment,
                shadow: (
                    shadow_opacity,
                    shadow_blur,
                    shadow_offset_x,
                    shadow_offset_y,
                ),
                background_corner_radius,
                background_noise,
                background_blur,
                border_thickness,
                border_color,
                frame_style,
                view: (
                    canvas_t.offset_x,
                    canvas_t.offset_y,
                    canvas_t.scale,
                    t.offset_x,
                    t.offset_y,
                    t.scale,
                ),
                static_transform: Some(preview_transform),
                quick_effect,
            };
            let scene_surface = {
                let cached = static_scene_base
                    .borrow()
                    .as_ref()
                    .filter(|(cached_key, _)| *cached_key == scene_key)
                    .map(|(_, surface)| surface.clone());
                cached.or_else(|| {
                    let surface = offscreen_surface(width, height, device_scale)?;
                    let scene_context = Context::new(&surface).ok()?;
                    let _ = paint_base(&scene_context, quick_effect, true);
                    let base = static_card_base_surface(
                        &static_card_base,
                        &working_image,
                        working_image_revision,
                        target_edge,
                        false,
                    )?;
                    let mut appearance = static_card_appearance(
                        background_corner_radius,
                        frame_style,
                        border_thickness,
                        [
                            border_color.r,
                            border_color.g,
                            border_color.b,
                            border_color.a,
                        ],
                        shadow_opacity,
                        shadow_blur,
                        (shadow_offset_x, shadow_offset_y),
                    );
                    if has_background {
                        appearance.background_fill_type =
                            crate::recording::editor::model::MotionBackgroundFillType::Color;
                    }
                    let _ = scene_context.save();
                    clip_static_scene(&scene_context);
                    paint_static_motion_card(
                        &scene_context,
                        &base.surface,
                        layout,
                        canvas_t,
                        preview_transform,
                        &appearance,
                        quick_effect,
                    );
                    let _ = scene_context.restore();
                    surface.flush();
                    *static_scene_base.borrow_mut() = Some((scene_key.clone(), surface.clone()));
                    Some(surface)
                })
            };
            // Freeze the committed vectors for this gesture, just as on a
            // flat canvas. The live object is painted separately above them.
            let editing_action_index = editing_action_index.or(live_action);
            let mut annotations_baked = false;
            let scene_surface = scene_surface.map(|base| {
                if !cache_drag {
                    return base;
                }
                let cached = drag_frame
                    .borrow()
                    .as_ref()
                    .filter(|(key, len, editing, _)| {
                        *key == scene_key && *len == actions_len && *editing == editing_action_index
                    })
                    .map(|(_, _, _, frame)| frame.clone());
                let frame = cached.or_else(|| {
                    let frame = offscreen_surface(width, height, device_scale)?;
                    let drawing = Context::new(&frame).ok()?;
                    drawing.set_source_surface(&base, 0.0, 0.0).ok()?;
                    drawing.paint().ok()?;
                    clip_static_scene(&drawing);
                    let committed = state_draw.lock().unwrap().actions.clone();
                    draw_projected_annotations(
                        &drawing,
                        t,
                        &committed,
                        editing_action_index,
                        None,
                        None,
                        None,
                        &text_font_family,
                        text_size,
                        image_width,
                        image_height,
                        background_corner_radius,
                    );
                    frame.flush();
                    *drag_frame.borrow_mut() =
                        Some((scene_key, actions_len, editing_action_index, frame.clone()));
                    Some(frame)
                });
                annotations_baked = frame.is_some();
                frame.unwrap_or(base)
            });
            if let Some(scene_surface) = scene_surface {
                let _ = context.save();
                context.set_operator(cairo::Operator::Source);
                if context.set_source_surface(&scene_surface, 0.0, 0.0).is_ok() {
                    context.source().set_filter(cairo::Filter::Bilinear);
                    let _ = context.paint();
                }
                let _ = context.restore();
            } else {
                paint_base(context, interactive_frame, true);
                let _ = context.save();
                clip_static_scene(context);
                if let Some(base) = static_card_base_surface(
                    &static_card_base,
                    &working_image,
                    working_image_revision,
                    target_edge,
                    false,
                ) {
                    let mut appearance = static_card_appearance(
                        background_corner_radius,
                        frame_style,
                        border_thickness,
                        [
                            border_color.r,
                            border_color.g,
                            border_color.b,
                            border_color.a,
                        ],
                        shadow_opacity,
                        shadow_blur,
                        (shadow_offset_x, shadow_offset_y),
                    );
                    if has_background {
                        appearance.background_fill_type =
                            crate::recording::editor::model::MotionBackgroundFillType::Color;
                    }
                    paint_static_motion_card(
                        context,
                        &base.surface,
                        layout,
                        canvas_t,
                        preview_transform,
                        &appearance,
                        quick_effect,
                    );
                }
                let _ = context.restore();
            }
            let _ = context.save();
            clip_static_scene(context);
            let fallback;
            let committed = if cache_drag && !annotations_baked {
                fallback = state_draw.lock().unwrap().actions.clone();
                &fallback
            } else {
                &actions
            };
            draw_projected_annotations(
                context,
                t,
                committed,
                editing_action_index,
                if live_action.is_some() {
                    selected_action.as_ref()
                } else {
                    draft_action.as_ref()
                },
                active_text_bounds.as_ref(),
                active_text_input.as_ref(),
                &text_font_family,
                text_size,
                image_width,
                image_height,
                background_corner_radius,
            );
            paint_watermark(context);
            paint_studio_mark(context, t);
            draw_static_selection_overlay(
                context,
                t,
                selected_tool,
                selected_action.as_ref(),
                select_resize_handle,
                active_text_bounds.as_ref(),
                active_text_input.as_ref(),
                arrow_editing_controls,
            );
            let _ = context.restore();
            // Draw the handles outside the stage clip so the full square
            // remains visible even when the image touches the stage edge.
            if selected_tool == Tool::Crop {
                if let Some(rect) = crop_rect {
                    crate::capture::editor::render::draw_mapped_crop_overlay(
                        context,
                        image_width,
                        image_height,
                        rect,
                        true,
                        1.0,
                        |point| t.image_to_view(point),
                    );
                }
            }
            *transform_draw.lock().unwrap() = t;
            return;
        }
        *transform_draw.lock().unwrap() = t;

        // Annotating repaints at pointer rate, but nothing under the
        // annotations moves. Paint that base from a raster kept at the
        // on-screen size, rebuilt only when something it depends on changes;
        // while a pen or highlighter stroke is drawn, the raster also carries
        // the committed annotations so each frame only adds the live stroke.
        // Appearance edits change the base on every event, so a burst keeps
        // painting it directly with the cheap filters instead.
        let editing_action_index = active_text_input
            .as_ref()
            .and_then(|input| input.editing_action_index)
            .or(live_action);
        let mut annotations_baked = false;
        let mut base_painted = false;
        if !interactive_preview.active() {
            let (device_x, device_y) = context.target().device_scale();
            let device_scale = device_x
                .max(device_y)
                .max(f64::from(widget.scale_factor()))
                .max(1.0);
            let key = BaseKey {
                size: (width, height),
                device_scale,
                prefers_dark,
                working_revision: working_image_revision,
                background_style: background_style.clone(),
                background_resolution: background_resolution(
                    &background_style,
                    &motion_runtime,
                    &wallpaper_cache,
                ),
                background_padding,
                background_aspect_ratio,
                background_insert,
                background_alignment,
                shadow: (
                    shadow_opacity,
                    shadow_blur,
                    shadow_offset_x,
                    shadow_offset_y,
                ),
                background_corner_radius,
                background_noise,
                background_blur,
                border_thickness,
                border_color,
                frame_style,
                view: (
                    canvas_t.offset_x,
                    canvas_t.offset_y,
                    canvas_t.scale,
                    t.offset_x,
                    t.offset_y,
                    t.scale,
                ),
                static_transform: None,
                quick_effect: false,
            };
            let base = {
                let cached = base_layer
                    .borrow()
                    .as_ref()
                    .filter(|(cached_key, _)| *cached_key == key)
                    .map(|(_, surface)| surface.clone());
                cached.or_else(|| {
                    let surface = offscreen_surface(width, height, device_scale)?;
                    let resolved = {
                        let base = Context::new(&surface).ok()?;
                        paint_base(&base, false, false)
                    };
                    surface.flush();
                    if resolved {
                        *base_layer.borrow_mut() = Some((key.clone(), surface.clone()));
                    }
                    Some(surface)
                })
            };
            let frame = match base {
                Some(base) if cache_drag => {
                    let cached = drag_frame
                        .borrow()
                        .as_ref()
                        .filter(|(cached_key, len, editing, _)| {
                            *cached_key == key
                                && *len == actions_len
                                && *editing == editing_action_index
                        })
                        .map(|(_, _, _, frame)| frame.clone());
                    let frame = cached.or_else(|| {
                        let frame = offscreen_surface(width, height, device_scale)?;
                        {
                            let drawing = Context::new(&frame).ok()?;
                            drawing.set_operator(cairo::Operator::Source);
                            drawing.set_source_surface(&base, 0.0, 0.0).ok()?;
                            drawing.paint().ok()?;
                            drawing.set_operator(cairo::Operator::Over);
                            let _ = drawing.save();
                            clip_static_scene(&drawing);
                            drawing.translate(t.offset_x, t.offset_y);
                            drawing.scale(t.scale, t.scale);
                            crate::capture::editor::render::clip_annotation_content_to_canvas(
                                &drawing, t,
                            );
                            let committed = state_draw.lock().unwrap().actions.clone();
                            draw_committed_annotations(&drawing, &committed, editing_action_index);
                            let _ = drawing.restore();
                        }
                        frame.flush();
                        *drag_frame.borrow_mut() =
                            Some((key, actions_len, editing_action_index, frame.clone()));
                        Some(frame)
                    });
                    annotations_baked = frame.is_some();
                    frame.or(Some(base))
                }
                base => base,
            };
            if let Some(frame) = frame {
                let _ = context.save();
                context.set_operator(cairo::Operator::Source);
                if context.set_source_surface(&frame, 0.0, 0.0).is_ok() {
                    context.source().set_filter(cairo::Filter::Bilinear);
                    let _ = context.paint();
                    base_painted = true;
                }
                let _ = context.restore();
            }
        }
        if !base_painted {
            annotations_baked = false;
            paint_base(context, interactive_frame, false);
        }
        context.set_operator(cairo::Operator::Over);
        let _ = context.save();
        clip_static_scene(context);
        context.translate(t.offset_x, t.offset_y);
        context.scale(t.scale, t.scale);
        let _ = context.save();
        crate::capture::editor::render::clip_annotation_content_to_canvas(context, t);
        if selected_tool == Tool::Crop {
            // Wallpaper padding is editable normally, but isn't source content.
            crate::capture::editor::render::rounded_rect_path(
                context,
                0.0,
                0.0,
                image_width,
                image_height,
                background_corner_radius * background_scale_factor,
            );
            context.clip();
        }

        if !annotations_baked {
            if cache_drag {
                // A stroke frame skips the per-frame clone; this is the
                // fallback when no raster could carry the annotations.
                let committed = state_draw.lock().unwrap().actions.clone();
                draw_committed_annotations(context, &committed, editing_action_index);
            } else {
                draw_committed_annotations(context, &actions, editing_action_index);
            }
        }

        if live_action.is_some() {
            if let Some(arrow) = selected_action.as_ref() {
                draw_annotation_action(context, arrow);
            }
        }
        if let Some(draft) = draft_action {
            draw_draft_action(context, &draft);
        }
        let _ = context.restore();

        let _ = context.restore();

        // The watermark and Studio preview mark sit above the composition,
        // under the selection chrome.
        paint_watermark(context);
        paint_studio_mark(context, t);

        let _ = context.save();
        context.translate(t.offset_x, t.offset_y);
        context.scale(t.scale, t.scale);

        // In Text tool mode: draw hover outline for the text action under the cursor.
        if selected_tool == Tool::Text && active_text_bounds.is_none() {
            if let Some(hover_idx) = hovered_text_action_index {
                if let Some(AnnotationAction::Text {
                    position,
                    text,
                    font,
                    max_width,
                    ..
                }) = actions.get(hover_idx)
                {
                    let available_width = max_width.unwrap_or_else(|| {
                        (working_image.width() as f64 - position.x).max(font.size * 1.8)
                    });
                    let mut text_bounds =
                        text_action_bounds(context, *position, text, font, Some(available_width));
                    if has_canvas {
                        let (min_bx, min_by, max_bx, max_by) = t.canvas_bounds_in_image_coords();
                        let min_ix = min_bx.round() as i32;
                        let min_iy = min_by.round() as i32;
                        let max_ix = (max_bx.round() as i32 - text_bounds.rect.width).max(min_ix);
                        let max_iy = (max_by.round() as i32 - text_bounds.rect.height).max(min_iy);
                        text_bounds.rect.x = text_bounds.rect.x.clamp(min_ix, max_ix);
                        text_bounds.rect.y = text_bounds.rect.y.clamp(min_iy, max_iy);
                    } else {
                        text_bounds.rect.x = text_bounds.rect.x.clamp(
                            0,
                            (working_image.width() as i32 - text_bounds.rect.width).max(0),
                        );
                        text_bounds.rect.y = text_bounds.rect.y.clamp(
                            0,
                            (working_image.height() as i32 - text_bounds.rect.height).max(0),
                        );
                    }
                    text_bounds.sync_handles();
                    draw_text_edit_border(context, &text_bounds, t.scale);
                }
            }
        }

        if let Some(selected_action) = selected_action.as_ref() {
            // Draw border + handles for a selected Text action in both
            // Select tool mode and Text tool mode (e.g. during drag-to-move).
            let show_text_handles = (selected_tool == Tool::Select || selected_tool == Tool::Text)
                && active_text_bounds.is_none();

            if show_text_handles {
                if let AnnotationAction::Text {
                    position,
                    text,
                    font,
                    max_width,
                    ..
                } = selected_action
                {
                    let available_width = max_width.unwrap_or_else(|| {
                        (working_image.width() as f64 - position.x).max(font.size * 1.8)
                    });
                    let mut text_bounds =
                        text_action_bounds(context, *position, text, font, Some(available_width));
                    if has_canvas {
                        let (min_bx, min_by, max_bx, max_by) = t.canvas_bounds_in_image_coords();
                        let min_ix = min_bx.round() as i32;
                        let min_iy = min_by.round() as i32;
                        let max_ix = (max_bx.round() as i32 - text_bounds.rect.width).max(min_ix);
                        let max_iy = (max_by.round() as i32 - text_bounds.rect.height).max(min_iy);
                        text_bounds.rect.x = text_bounds.rect.x.clamp(min_ix, max_ix);
                        text_bounds.rect.y = text_bounds.rect.y.clamp(min_iy, max_iy);
                    } else {
                        text_bounds.rect.x = text_bounds.rect.x.clamp(
                            0,
                            (working_image.width() as i32 - text_bounds.rect.width).max(0),
                        );
                        text_bounds.rect.y = text_bounds.rect.y.clamp(
                            0,
                            (working_image.height() as i32 - text_bounds.rect.height).max(0),
                        );
                    }
                    text_bounds.sync_handles();
                    draw_text_edit_border(context, &text_bounds, t.scale);
                    draw_text_edit_handles(context, &text_bounds, None, t.scale);
                }
            }

            if selected_tool == Tool::Select
                || selected_tool == Tool::Arrow
                || (matches!(selected_tool, Tool::Box | Tool::Circle)
                    && matches!(
                        selected_action,
                        AnnotationAction::Box { .. } | AnnotationAction::Circle { .. }
                    ))
                || (selected_tool == Tool::Obfuscate
                    && matches!(selected_action, AnnotationAction::Obfuscate { .. }))
                || (selected_tool == Tool::Focus
                    && matches!(selected_action, AnnotationAction::Focus { .. }))
                || (selected_tool == Tool::Number
                    && matches!(selected_action, AnnotationAction::Number { .. }))
            {
                if let AnnotationAction::Text { .. } = selected_action {
                    // Already handled above.
                } else if let AnnotationAction::Arrow {
                    start,
                    end,
                    stroke_size,
                    style,
                    control_points,
                    ..
                } = selected_action
                {
                    draw_arrow_selection_outline(
                        context,
                        *start,
                        *end,
                        *stroke_size,
                        *style,
                        control_points.clone(),
                        t.scale,
                    );
                } else if matches!(selected_action, AnnotationAction::Line { .. }) {
                    // Intentionally show no crop-like selection outline or handles for lines.
                } else {
                    let selection_padding = if matches!(
                        selected_action,
                        AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
                    ) {
                        0.0
                    } else {
                        selection_hit_padding_for_scale(t.scale)
                    };
                    if let Some(bounds) =
                        action_bounds_with_padding(selected_action, selection_padding)
                    {
                        if !matches!(
                            selected_action,
                            AnnotationAction::Box { .. } | AnnotationAction::Circle { .. }
                        ) {
                            draw_selection_outline(context, bounds, t.scale);
                        }
                    }

                    let handles = action_resize_handles(selected_action);
                    if !handles.is_empty() {
                        draw_selection_handles(context, &handles, select_resize_handle, t.scale);
                    }
                }
            }

            // The active text edit overlay (border + handles) is drawn by the
            // unconditional block below, which also handles clamping and cursor
            // rendering. Do NOT draw it here a second time.
        }

        // Draw arrow control handles when: (a) editing controls are active, OR
        // (b) Arrow or Select tool is selected and an existing arrow is selected.
        let show_handles = arrow_editing_controls
            || ((selected_tool == Tool::Arrow || selected_tool == Tool::Select)
                && selected_action
                    .as_ref()
                    .map(|a| matches!(a, AnnotationAction::Arrow { .. }))
                    .unwrap_or(false));

        if show_handles {
            if let Some(AnnotationAction::Arrow {
                control_points: Some(handles),
                color,
                ..
            }) = selected_action.as_ref()
            {
                draw_arrow_control_handles(context, handles.clone(), *color, t.scale);
            }
        }

        // Draw active text edit overlay (border + handles)
        if let Some(bounds) = active_text_bounds.as_ref() {
            let mut bounds = bounds.clone();
            if has_canvas {
                let (min_bx, min_by, max_bx, max_by) = t.canvas_bounds_in_image_coords();
                let min_ix = min_bx.round() as i32;
                let min_iy = min_by.round() as i32;
                let max_ix = (max_bx.round() as i32 - bounds.rect.width).max(min_ix);
                let max_iy = (max_by.round() as i32 - bounds.rect.height).max(min_iy);
                bounds.rect.x = bounds.rect.x.clamp(min_ix, max_ix);
                bounds.rect.y = bounds.rect.y.clamp(min_iy, max_iy);
            } else {
                bounds.rect.x = bounds
                    .rect
                    .x
                    .clamp(0, (working_image.width() as i32 - bounds.rect.width).max(0));
                bounds.rect.y = bounds.rect.y.clamp(
                    0,
                    (working_image.height() as i32 - bounds.rect.height).max(0),
                );
            }
            bounds.sync_handles();
            if let Some(input) = active_text_input.as_ref() {
                let font = crate::capture::editor::types::FontSettings {
                    family: text_font_family.clone(),
                    size: text_size,
                    style: crate::capture::editor::types::FontStyle::Normal,
                    decoration: crate::capture::editor::types::TextDecoration::None,
                    alignment: crate::capture::editor::types::TextAlignment::Left,
                };
                draw_active_text_input(
                    context,
                    &bounds,
                    &input.text,
                    input.cursor_position,
                    input.cursor_visible,
                    input.color,
                    &font,
                );
            }
            draw_text_edit_border(context, &bounds, t.scale);
            draw_text_edit_handles(context, &bounds, active_text_drag_handle.clone(), t.scale);
        }
        if selected_tool == Tool::Crop {
            if let Some(rect) = crop_rect {
                crate::capture::editor::render::draw_crop_overlay(
                    context,
                    image_width,
                    image_height,
                    rect,
                    true,
                    t.scale,
                );
            }
        }
        let _ = context.restore();
    });
}

/// Blur the background layer for the Appearance slider. The source may be a
/// surface the Motion runtime also holds, so it is never borrowed in place; if
/// the blur cannot be produced the unblurred fill is kept rather than dropping
/// the background entirely.
fn blurred_preview_background(
    source: &ImageSurface,
    amount: f64,
    canvas_width: f64,
    work_edge: f64,
) -> ImageSurface {
    if amount <= 0.001 {
        return source.clone();
    }
    blur_background_surface(source, amount, canvas_width, work_edge)
        .unwrap_or_else(|| source.clone())
}

fn draw_rounded_rect_path(
    context: &cairo::Context,
    width: f64,
    height: f64,
    corner_radius: f64,
    expansion: f64,
) {
    let r = corner_radius + expansion;
    let x = -expansion;
    let y = -expansion;
    let w = width + expansion * 2.0;
    let h = height + expansion * 2.0;

    // Same smooth outline as export; zero/negative radius stays a sharp rect.
    crate::capture::editor::render::rounded_rect_path(context, x, y, w, h, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_slider_clears_every_corner_of_a_tilted_selection() {
        use crate::capture::editor::types::Point;
        let canvas = ViewTransform::for_image(800.0, 600.0);
        let mut view = canvas;
        apply_static_preview_transform(
            &mut view,
            canvas,
            BackgroundComposition::new(800.0, 600.0).compute(),
            true,
            StaticImageTransform {
                yaw: 24.0,
                pitch: -20.0,
                roll: 12.0,
                ..Default::default()
            },
        );
        let rect = Rect {
            x: 50,
            y: 70,
            width: 500,
            height: 220,
        };
        let (cx, top, height) = super::super::floating_bar::effect_slider_anchor(view, rect);
        let corners = [(50.0, 70.0), (550.0, 70.0), (550.0, 290.0), (50.0, 290.0)]
            .map(|(x, y)| view.image_to_view(Point { x, y }));
        for p in corners {
            assert!(p.y >= top && p.y <= top + height + 1e-6);
        }
        let left = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let right = corners
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((cx - (left + right) * 0.5).abs() < 1e-6);
    }

    #[test]
    fn tilted_arrow_handle_round_trips_on_the_painted_curve() {
        use crate::capture::editor::{render::arrow_handle_centres, types::Point};
        let canvas = ViewTransform::for_image(800.0, 600.0);
        let mut t = canvas;
        let layout = BackgroundComposition::new(800.0, 600.0).compute();
        apply_static_preview_transform(
            &mut t,
            canvas,
            layout,
            true,
            StaticImageTransform {
                yaw: 24.0,
                pitch: -20.0,
                roll: 12.0,
                zoom: 1.3,
                ..Default::default()
            },
        );
        let points = [
            Point { x: 50.0, y: 150.0 },
            Point { x: 380.0, y: 780.0 },
            Point { x: 730.0, y: 100.0 },
        ];
        use crate::capture::editor::types::{ArrowStyle, DrawColor};
        // Zoom and roll can put the ends outside the original viewport.
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1600, 1200).unwrap();
        let cr = Context::new(&surface).unwrap();
        cr.translate(400.0, 300.0);
        let controls = Some(points.to_vec());
        let geometry = crate::capture::editor::render::arrow_geometry(
            points[0],
            points[2],
            4.0,
            ArrowStyle::Double,
            &controls,
        )
        .unwrap();
        draw_projected_action(
            &cr,
            t,
            &AnnotationAction::Arrow {
                start: points[0],
                end: points[2],
                color: DrawColor::new(1.0, 1.0, 1.0, 1.0),
                stroke_size: 4.0,
                style: ArrowStyle::Double,
                control_points: controls,
                shadow: false,
                reversed: false,
            },
        );
        drop(cr);
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        for p in arrow_handle_centres(&points)
            .iter()
            .chain(geometry.heads.iter().flatten())
        {
            let view = t.image_to_view(*p);
            let hit = t.view_to_image(view);
            assert!((hit.x - p.x).hypot(hit.y - p.y) < 1e-6);
            let x = (view.x + 400.0).floor() as usize;
            let y = (view.y + 300.0).floor() as usize;
            assert!(data[y * stride + x * 4 + 3] > 0, "missing ink at {view:?}");
        }
    }

    #[test]
    fn editing_tools_keep_the_saved_transform_visible_including_crop() {
        let layout = BackgroundComposition::new(800.0, 600.0).compute();
        let stored = StaticImageTransform {
            pos_x: 1.0,
            yaw: 18.0,
            ..Default::default()
        };
        assert_eq!(
            preview_layout_for_tool(layout, stored, Tool::Background),
            layout
        );
        for tool in [
            Tool::Select,
            Tool::Pen,
            Tool::Highlighter,
            Tool::Arrow,
            Tool::Line,
            Tool::Box,
            Tool::Circle,
            Tool::Text,
            Tool::Number,
            Tool::Obfuscate,
            Tool::Focus,
        ] {
            assert_eq!(
                preview_layout_for_tool(layout, stored, tool),
                layout,
                "{tool:?} must keep the tilted/zoomed preview instead of recentering"
            );
        }
        let fitted = preview_layout_for_tool(layout, stored, Tool::Crop);
        let canvas = ViewTransform::for_image(800.0, 600.0);
        let mut t = canvas;
        apply_static_preview_transform(&mut t, canvas, fitted, true, stored);
        assert_eq!(
            t.static_preview.unwrap().transform.rotation_y,
            stored.motion_transform().rotation_y
        );
        for (x, y) in [(0.0, 0.0), (800.0, 0.0), (800.0, 600.0), (0.0, 600.0)] {
            let view = t.image_to_view(crate::capture::editor::types::Point { x, y });
            assert!(view.x >= -1e-6 && view.x <= layout.canvas_width + 1e-6);
            assert!(view.y >= -1e-6 && view.y <= layout.canvas_height + 1e-6);
            let hit = t.view_to_image(view);
            assert!((hit.x - x).hypot(hit.y - y) < 1e-6);
        }
    }

    #[test]
    fn frozen_static_card_matches_motion_at_yaw_pitch_and_position_extremes() {
        use crate::capture::editor::composition::BackgroundComposition;
        use crate::capture::editor::image_transform::StaticImageTransform;
        use crate::capture::editor::types::{BackgroundAlignment, BackgroundStyle, DrawColor};
        use crate::recording::editor::model::{MotionAppearance, MotionFrame};

        fn pixels(surface: &mut ImageSurface) -> image::RgbaImage {
            surface.flush();
            let width = surface.width() as u32;
            let height = surface.height() as u32;
            let stride = surface.stride() as usize;
            let data = surface.data().expect("rendered surface data");
            crate::capture::editor::render::cairo_argb_to_rgba_image(
                width,
                height,
                stride,
                data.as_ref(),
            )
        }

        let image = RgbaImage::from_fn(48, 32, |x, y| {
            image::Rgba([200, (x * 5) as u8, (y * 7) as u8, 255])
        });
        let card_surface = rgba_image_to_surface(&image).expect("card surface");
        let frame_style = crate::capture::editor::types::FrameStyle::Stack;
        let static_layout = BackgroundComposition::new(48.0, 32.0)
            .with_style(BackgroundStyle::PlainColor(DrawColor::new(
                0.08, 0.18, 0.7, 1.0,
            )))
            .with_padding(24.0)
            .with_insert(0.0)
            .with_alignment(BackgroundAlignment::Center)
            .with_corner_radius(8.0)
            .with_frame_style(frame_style)
            .with_frame_border_thickness(5.0)
            .compute();
        let motion_appearance = MotionAppearance {
            background_padding: 24.0,
            background_alignment: BackgroundAlignment::Center,
            background_fill_type: crate::recording::editor::model::MotionBackgroundFillType::Color,
            background_color: [0.08, 0.18, 0.7, 1.0],
            border_radius: 8.0,
            frame_style,
            border_thickness: 5.0,
            shadow_opacity: 0.5,
            ..MotionAppearance::default()
        };
        let motion_layout = super::super::motion_render::motion_canvas(
            48.0,
            32.0,
            &motion_appearance,
            &MotionFrame::default(),
        );
        assert_eq!(static_layout.canvas_width, motion_layout.canvas_width);
        assert_eq!(static_layout.canvas_height, motion_layout.canvas_height);
        assert_eq!(static_layout.image_rect, motion_layout.image_rect);

        for (pos_x, pos_y) in [(0.0, 0.0), (-1.0, -1.0), (1.0, 1.0)] {
            let frozen = StaticImageTransform {
                yaw: 0.0,
                pitch: -24.0,
                roll: 0.0,
                perspective: 0.18,
                pos_x,
                pos_y,
                zoom: 1.0,
            };
            let width = static_layout.canvas_width as i32;
            let height = static_layout.canvas_height as i32;
            let mut static_surface = ImageSurface::create(cairo::Format::ARgb32, width, height)
                .expect("static preview surface");
            let mut motion_surface = ImageSurface::create(cairo::Format::ARgb32, width, height)
                .expect("Motion preview surface");
            let appearance = static_card_appearance(
                8.0,
                frame_style,
                5.0,
                [1.0, 1.0, 1.0, 1.0],
                0.5,
                16.0,
                (0.0, 16.0),
            );
            {
                let context = Context::new(&static_surface).expect("static context");
                context.set_source_rgb(0.08, 0.18, 0.7);
                context.paint().expect("static background fill");
                let canvas = ViewTransform::for_image(48.0, 32.0);
                let base_cache = Rc::new(RefCell::new(None));
                let base = static_card_base_surface(&base_cache, &image, 1, i32::MAX, false)
                    .expect("static card base");
                paint_static_motion_card(
                    &context,
                    &base.surface,
                    static_layout,
                    canvas,
                    frozen,
                    &appearance,
                    false,
                );
            }
            {
                let context = Context::new(&motion_surface).expect("Motion context");
                context.set_source_rgb(0.08, 0.18, 0.7);
                context.paint().expect("Motion background fill");
                super::super::motion_render::draw_frozen_card(
                    &context,
                    &card_surface,
                    motion_layout,
                    MotionStage::rect_at(
                        0.0,
                        0.0,
                        motion_layout.canvas_width,
                        motion_layout.canvas_height,
                    ),
                    frozen.motion_transform(),
                    &appearance,
                );
            }
            let static_pixels = pixels(&mut static_surface);
            let motion_pixels = pixels(&mut motion_surface);
            assert_eq!(static_pixels, motion_pixels);
            if pos_x == 0.0 && pos_y == 0.0 {
                let wallpaper = static_pixels.get_pixel(2, 2);
                assert!(
                    wallpaper[2] > 150 && wallpaper[0] < 80,
                    "fixed fill: {wallpaper:?}"
                );
                let card = static_pixels.get_pixel(width as u32 / 2, height as u32 / 2);
                assert!(card[0] > card[2], "frozen card: {card:?}");
            }
        }
    }

    #[test]
    fn canvas_render_owns_draw_func_caches_and_lock_release() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("pub(super) struct CanvasRenderCaches")
                && production.contains("pub(super) fn install_canvas_draw_func(")
                && production.contains("drawing_area.set_draw_func(move |widget, context, width, height| {")
                && production.contains("IMPORTANT: do not hold the state mutex while performing cairo drawing")
                && production.contains("draw_canvas_checkerboard_background")
                && production.contains("draw_annotation_action")
                && production.contains("draw_arrow_control_handles")
                && production.contains("AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }")
                && production.contains("0.0")
                && production.contains("paint_card_shadow(")
                && production.contains("fn draw_rounded_rect_path"),
            "canvas_render.rs must own render caches, set_draw_func, lock-release snapshot, and rounded-rect helper"
        );
    }

    /// The preview centres in the pane, and the toolbar/dock strip is a floor
    /// rather than the line it is centred on. Centring in the strip below the
    /// chrome is what left the lopsided gap the taller image editor exposed.
    #[test]
    fn static_canvas_centres_the_preview_in_the_pane_not_under_the_chrome() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("super::canvas::centred_canvas_top(")
                && production.contains("super::canvas::centred_viewport_x(")
                && !production.contains("initial_viewport_offset(")
                && !production.contains("canvas_offset_y = top_pad"),
            "the static canvas must centre the preview in the pane, clamping only to the \
             toolbar/dock floor",
        );
    }

    #[test]
    fn static_canvas_grains_the_fill_from_editor_state() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("st.background_noise")
                && production.contains("paint_background_noise("),
            "the static canvas must paint the fill grain from EditorState, like the Motion preview",
        );
    }

    #[test]
    fn static_canvas_blurs_the_fill_from_editor_state() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("st.background_blur")
                && production.contains("blur_background_surface("),
            "the static canvas must blur the fill from EditorState, like the Motion preview",
        );
    }

    /// A pointer-rate annotation frame must not repaint the fill, shadow and
    /// screenshot: the base comes from a raster keyed on what it depends on,
    /// and a pen stroke reuses one with the committed annotations baked in.
    #[test]
    fn annotating_paints_the_base_from_a_cached_raster() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("if !interactive_preview.active() {")
                && production.contains("paint_base(&base, false, false)")
                && production
                    .contains("*base_layer.borrow_mut() = Some((key.clone(), surface.clone()));")
                && production.contains(
                    "*cached_key == key\n                                && *len == actions_len"
                )
                && production.contains("if !annotations_baked {"),
            "annotating must reuse the cached base and stroke frame",
        );
    }

    #[test]
    fn offscreen_rasters_cover_the_widget_at_device_resolution() {
        let surface = offscreen_surface(300, 200, 2.0).expect("surface");
        assert_eq!((surface.width(), surface.height()), (600, 400));
        assert_eq!(surface.device_scale(), (2.0, 2.0));
        assert!(offscreen_surface(0, 200, 1.0).is_none());
        assert!(offscreen_surface(10_000, 10_000, 1.0).is_none());
    }

    #[test]
    fn committed_annotations_skip_the_edited_text_and_baked_effects() {
        use crate::capture::editor::types::{DrawColor, Point};
        let line = |x: f64| AnnotationAction::Line {
            start: Point { x, y: 1.0 },
            end: Point { x, y: 9.0 },
            color: DrawColor::new(1.0, 0.0, 0.0, 1.0),
            stroke_size: 2.0,
            shadow: false,
        };
        let surface = ImageSurface::create(cairo::Format::ARgb32, 20, 10).unwrap();
        {
            let context = Context::new(&surface).unwrap();
            draw_committed_annotations(&context, &[line(4.0), line(14.0)], Some(1));
        }
        let mut surface = surface;
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let alpha_at = |x: usize| data[5 * stride + x * 4 + 3];
        assert!(alpha_at(4) > 0, "a committed line is drawn");
        assert_eq!(
            alpha_at(14),
            0,
            "the action being edited is left to the editor"
        );
    }

    /// Re-blurring the whole fill per slider tick stuttered next to the cheap
    /// controls around it. A live burst bakes the blur small and the tail
    /// upgrades it. The tier must ride the surface's edge, not the cache key, or
    /// every unrelated slider drag (padding, radius, noise) would re-blur the
    /// fill.
    #[test]
    fn background_blur_drops_resolution_during_a_live_burst() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("let blur_work_edge = if interactive {")
                && production.contains("canvas_edge.clamp(96.0, 128.0)")
                && production.contains("canvas_edge.clamp(256.0, 512.0)")
                && production.contains("blur_work_edge > background_edge_draw.get() + 0.5")
                && production.contains("background_edge_draw.set(built_edge);"),
            "the blur tier must ride the surface edge, not invalidate the cache key",
        );
    }

    /// The card drop shadow is one painter shared with the Motion preview, so
    /// the Appearance Shadow controls look the same in both modes. Rasterizing
    /// the static shadow at canvas resolution and scaling it down was what made
    /// the two previews diverge; the static path must go through the shared
    /// painter in view space.
    #[test]
    fn static_canvas_uses_the_shared_motion_card_shadow() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("paint_card_shadow(")
                && production.contains("scene_stage")
                && production.contains("image_width * t.scale")
                && production
                    .contains("background_corner_radius * background_scale_factor * t.scale,")
                && !production.contains("render_shadow_layer("),
            "the static preview must paint its card shadow with the same painter Motion uses, \
             passing the card's corner radius so the shadow is rounded too",
        );
    }

    /// A stop drag repaints the static preview every frame, so the gradient it
    /// rasters must stay small. It carried the whole canvas edge to begin with,
    /// and that is what made the drag stutter next to the video editor.
    #[test]
    fn static_canvas_rasters_the_gradient_at_the_video_editors_preview_size() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("const GRADIENT_PREVIEW_WIDTH: u32 = 480;")
                && production.contains("render_gradient(")
                && production.contains("GRADIENT_PREVIEW_WIDTH,"),
            "the static gradient raster must be sized by GRADIENT_PREVIEW_WIDTH, matching the video editor's preview texture",
        );
    }

    #[test]
    fn interactive_drags_repaint_with_the_cheap_image_filter() {
        let source = include_str!("canvas_render.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("st.select_drag_anchor.is_some()")
                && production.contains("st.drag_start.is_some()")
                && production.contains("st.active_text_is_dragging")
                && production.contains("st.arrow_control_dragging.is_some()")
                && production.contains("interactive_preview.active()")
                && production.contains("editor_interactive_image_filter()")
                && production.contains("editor_image_filter_for_scale(scale)")
                && production.contains("pick_image_filter(canvas_t.scale)")
                && production.contains("pick_image_filter(t.scale)"),
            "Pointer-rate frames must blit with the cheap image filter; the resting frame keeps the quality one"
        );
    }

    /// The Appearance burst is what keeps a stop drag cheap: no `EditorState`
    /// drag field moves, so without it every drag frame paid the quality
    /// resample the interactive filter exists to avoid.
    #[test]
    fn an_appearance_burst_keeps_frames_cheap_until_the_tail_expires() {
        // The burst schedules on the default main context, which the GTK test
        // thread owns once it exists, so the whole check runs on that thread.
        let Some(()) = crate::test_support::with_gtk(|| {
            let draws = Rc::new(Cell::new(0));
            let preview = InteractivePreview::with_tail(
                Duration::from_millis(20),
                Rc::new({
                    let draws = draws.clone();
                    move || draws.set(draws.get() + 1)
                }),
            );
            assert!(!preview.active(), "a resting canvas is not interactive");
            preview.touch();
            assert!(preview.active(), "an interaction turns the burst on");
            // The burst has expired on its own, and the one quality repaint it
            // owes has landed.
            std::thread::sleep(Duration::from_millis(60));
            while gtk4::glib::MainContext::default().iteration(false) {}
            assert!(!preview.active(), "the burst must expire on its own");
            assert_eq!(draws.get(), 1, "the burst owes exactly one resting repaint");
        }) else {
            return;
        };
    }
}
