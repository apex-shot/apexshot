use gtk4::cairo::{Context, Format, ImageSurface};
use gtk4::prelude::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use super::{MotionHoverTrack, MotionRuntime};
use crate::capture::editor::studio_watermark::ScreenRect;
use crate::capture::editor::window::motion_render::{
    motion_canvas, motion_preview_card_layout, motion_preview_scene_rect, motion_source_size,
};
use crate::recording::editor::model::{MotionAppearance, MotionState};

use super::super::studio_mark::StudioMark;

/// Keep the selected empty title addressable while editing. Only preview
/// rendering and hit testing see the hint, never history or exports.
pub(super) fn preview_motion(runtime: &MotionRuntime) -> Cow<'_, MotionState> {
    use crate::recording::editor::model::MotionTextAnimation;
    let mut motion = Cow::Borrowed(&runtime.motion);
    if runtime.playing {
        return motion;
    }
    if let Some(index) = motion.selected_text.filter(|&i| {
        motion
            .text_segments
            .get(i)
            .is_some_and(|line| !line.is_disabled && line.text.trim().is_empty())
    }) {
        let line = &mut motion.to_mut().text_segments[index];
        line.text = "Aa".into();
        line.format.color[3] = 0.55;
        line.format.word_styles.clear();
        line.animation = MotionTextAnimation::None;
        line.format.emphasis_animation = MotionTextAnimation::None;
        line.format.exit_animation = MotionTextAnimation::None;
    }
    motion
}

pub(super) fn draw_motion_preview(
    context: &Context,
    width: i32,
    height: i32,
    density: f64,
    runtime: &Rc<RefCell<MotionRuntime>>,
    prefers_dark: bool,
    studio_mark: &StudioMark,
) {
    runtime.borrow_mut().set_preview_density(density);
    draw_preview_frame(context, width, height, runtime, prefers_dark);
    paint_studio_mark(context, width, height, runtime, studio_mark);
}

/// A paused preview rendered without the outside title column, cached for the
/// length of one pointer drag. The drag overlay paints the only copy of the
/// text while the card reflow and watermark stay behind it.
pub(super) struct TextlessPreviewFrame {
    width: i32,
    height: i32,
    offset: (f64, f64),
    time_bits: u64,
    content_gen: u64,
    prefers_dark: bool,
    surface: ImageSurface,
}

/// Paint the paused scene with the outside titles suppressed and the moving
/// group supplied by the drag overlay. Keeping this off the normal preview
/// cache is what prevents a second, stationary copy of the text.
pub(super) fn draw_motion_preview_dragging(
    context: &Context,
    width: i32,
    height: i32,
    density: f64,
    runtime: &Rc<RefCell<MotionRuntime>>,
    prefers_dark: bool,
    studio_mark: &StudioMark,
    cache: &RefCell<Option<TextlessPreviewFrame>>,
    offset: (f64, f64),
) {
    runtime.borrow_mut().set_preview_density(density);
    let key = {
        let Ok(runtime) = runtime.try_borrow() else {
            return;
        };
        if runtime.card.is_none() {
            return;
        }
        (
            width.max(1),
            height.max(1),
            preview_time(&runtime).to_bits(),
            runtime.preview_content_gen,
            prefers_dark,
        )
    };
    let cached = cache.borrow().as_ref().is_some_and(|frame| {
        (
            frame.width,
            frame.height,
            frame.time_bits,
            frame.content_gen,
            frame.prefers_dark,
        ) == key
            && frame.offset == offset
    });
    if !cached {
        let Some(surface) = composite_preview_frame_without_outside_text(
            width,
            height,
            runtime,
            prefers_dark,
            offset,
        ) else {
            return;
        };
        *cache.borrow_mut() = Some(TextlessPreviewFrame {
            offset,
            width: key.0,
            height: key.1,
            time_bits: key.2,
            content_gen: key.3,
            prefers_dark: key.4,
            surface,
        });
    }
    if let Some(frame) = cache.borrow().as_ref() {
        blit_preview_frame(context, width, height, &frame.surface);
    }
    paint_studio_mark(context, width, height, runtime, studio_mark);
}

fn preview_card(runtime: &MotionRuntime) -> Option<(&ImageSurface, f64)> {
    runtime
        .card_preview
        .as_ref()
        .map(|card| (card, runtime.card_scale))
        .or_else(|| runtime.card.as_ref().map(|card| (card, 1.0)))
}

fn composite_preview_frame_without_outside_text(
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    prefers_dark: bool,
    offset: (f64, f64),
) -> Option<ImageSurface> {
    let backdrop = {
        let mut runtime = runtime.borrow_mut();
        cached_backdrop(&mut runtime, width, height, prefers_dark)?
    };
    let runtime = runtime.borrow();
    let (card, card_scale) = preview_card(&runtime)?;
    let inputs = PreviewInputs {
        width,
        height,
        time: preview_time(&runtime),
        live_preview: true,
        card_scale,
        density: runtime.preview_density,
        backdrop: &backdrop,
        card,
        motion: &preview_motion(&runtime),
        watermark: runtime.watermark_surface.as_ref(),
        drag_offset: Some(offset),
    };
    composite_preview_frame(&inputs)
}

/// The Studio mark over the rendered stage. Exporting Motion needs Studio, so
/// while the licence is locked the preview carries the mark over the
/// composition and the posed card, exactly where they are drawn.
fn paint_studio_mark(
    context: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    studio_mark: &StudioMark,
) {
    if !studio_mark.locked() {
        return;
    }
    let Ok(runtime) = runtime.try_borrow() else {
        return;
    };
    let Some(card) = runtime.card.as_ref() else {
        return;
    };
    let (widget_width, widget_height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let (source_w, source_h) = motion_source_size(card, 1.0);
    let composition = motion_canvas(
        source_w,
        source_h,
        &runtime.motion.appearance,
        &runtime.motion.frame,
    );
    let (scene_x, scene_y, scene_w, scene_h) = motion_preview_scene_rect(
        widget_width,
        widget_height,
        composition.canvas_width,
        composition.canvas_height,
    );
    let canvas = ScreenRect {
        x: scene_x,
        y: scene_y,
        width: scene_w,
        height: scene_h,
    };
    let layout = motion_preview_card_layout(
        card,
        widget_width,
        widget_height,
        &preview_motion(&runtime),
        preview_time(&runtime),
    );
    let (card_x, card_y, card_w, card_h) = layout.view_bounds();
    let image = ScreenRect {
        x: card_x,
        y: card_y,
        width: card_w,
        height: card_h,
    }
    .intersect(canvas)
    .unwrap_or(canvas);
    let visible = ScreenRect {
        x: 0.0,
        y: 0.0,
        width: widget_width,
        height: widget_height,
    };
    let frame = runtime
        .preview_frame
        .as_ref()
        .filter(|frame| frame.width == width.max(1) && frame.height == height.max(1))
        .map(|frame| &frame.surface);
    studio_mark.paint_frame(context, frame, canvas, image, visible);
}

fn draw_preview_frame(
    context: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    prefers_dark: bool,
) {
    let (time, live, gen, stale) = {
        let runtime = runtime.borrow();
        if runtime.card.is_none() {
            return;
        }
        let time = preview_time(&runtime);
        let live = runtime.live_preview || runtime.playing || runtime.gradient_drag_active;
        let gen = runtime.preview_content_gen;
        let cached = runtime.preview_frame.as_ref();
        if let Some(frame) = cached {
            if preview_cache_hit(cached, width, height, time, live, gen) {
                blit_preview_frame(context, width, height, &frame.surface);
                return;
            }
        }
        (
            time,
            live,
            gen,
            cached.map(|frame| (frame.live_preview, frame.surface.clone())),
        )
    };
    let mut runtime = runtime.borrow_mut();
    let Some(backdrop) = cached_backdrop(&mut runtime, width, height, prefers_dark) else {
        return;
    };
    // A paused scrub can show the previous frame while the worker renders.
    // The first paused frame must instead show the exact position we stopped at.
    if let Some((was_live, surface)) = stale.as_ref() {
        if !live
            && !was_live
            && surface.width() == width.max(1)
            && surface.height() == height.max(1)
        {
            schedule_preview_job_locked(
                &mut runtime,
                width,
                height,
                time,
                live,
                gen,
                Some(backdrop),
            );
            blit_preview_frame(context, width, height, surface);
            return;
        }
    }
    // First frame with nothing cached yet (or any playing frame): composite
    // inline so the widget never paints empty — or stale — then keep the
    // result as the cache.
    let Some((card, card_scale)) = preview_card(&runtime) else {
        return;
    };
    let inputs = PreviewInputs {
        width,
        height,
        time,
        live_preview: live,
        card_scale,
        density: runtime.preview_density,
        backdrop: &backdrop,
        card,
        motion: &preview_motion(&runtime),
        watermark: runtime.watermark_surface.as_ref(),
        drag_offset: None,
    };
    if let Some(surface) = composite_preview_frame(&inputs) {
        blit_preview_frame(context, width, height, &surface);
        runtime.preview_frame = Some(super::session::PreviewFrame {
            width,
            height,
            time,
            live_preview: live,
            content_gen: gen,
            surface,
        });
    } else if let Some((_, surface)) = stale {
        blit_preview_frame(context, width, height, &surface);
    }
}

/// Effective preview time: the red hover line wins while idle over a clip,
/// exactly as before — only where the frame comes from has changed.
pub(in crate::capture::editor::window) fn preview_time(runtime: &MotionRuntime) -> f64 {
    let hover_time = if runtime.inline_text_edit.is_some() {
        None
    } else {
        runtime.hover_time
    };
    hover_preview_frame(
        &runtime.motion,
        hover_time,
        runtime.hover_track,
        runtime.playing,
    )
    .unwrap_or(runtime.motion.playhead)
}

fn preview_cache_hit(
    frame: Option<&super::session::PreviewFrame>,
    width: i32,
    height: i32,
    time: f64,
    live: bool,
    gen: u64,
) -> bool {
    frame.is_some_and(|frame| {
        frame.width == width
            && frame.height == height
            && frame.time.to_bits() == time.to_bits()
            && frame.live_preview == live
            && frame.content_gen == gen
    })
}

/// Everything a background composite needs. Plain data plus raw pixel
/// copies — the only shapes allowed across the thread boundary.
pub(super) struct PreviewJob {
    width: i32,
    height: i32,
    time: f64,
    live_preview: bool,
    card_scale: f64,
    density: f64,
    content_gen: u64,
    backdrop: super::session::PreviewPixels,
    card: Option<super::session::PreviewPixels>,
    motion: MotionState,
    watermark: Option<super::session::PreviewPixels>,
}

/// Borrowed inputs to the shared compositor. The worker rebuilds surfaces
/// from the transferred pixels, then calls through the same function as the
/// inline first frame — one code path, two threads.
struct PreviewInputs<'a> {
    width: i32,
    height: i32,
    time: f64,
    live_preview: bool,
    card_scale: f64,
    density: f64,
    backdrop: &'a ImageSurface,
    card: &'a ImageSurface,
    motion: &'a MotionState,
    watermark: Option<&'a ImageSurface>,
    drag_offset: Option<(f64, f64)>,
}

fn surface_to_pixels(surface: &ImageSurface) -> Option<super::session::PreviewPixels> {
    let stride = surface.stride();
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .ok()?;
    Some(super::session::PreviewPixels {
        width: surface.width(),
        height: surface.height(),
        stride,
        bytes,
    })
}

fn surface_from_pixels(pixels: super::session::PreviewPixels) -> Option<ImageSurface> {
    if pixels.width <= 0
        || pixels.height <= 0
        || pixels.stride <= 0
        || pixels.height.checked_mul(pixels.stride)? as usize != pixels.bytes.len()
    {
        return None;
    }
    ImageSurface::create_for_data(
        pixels.bytes,
        Format::ARgb32,
        pixels.width,
        pixels.height,
        pixels.stride,
    )
    .ok()
}

/// Queue one background composite unless one is already in flight (later
/// draws just mark the request dirty). Must be called with the runtime
/// already borrowed mutably by the draw.
fn schedule_preview_job_locked(
    runtime: &mut MotionRuntime,
    width: i32,
    height: i32,
    time: f64,
    live: bool,
    gen: u64,
    backdrop: Option<ImageSurface>,
) {
    if runtime.preview_busy {
        runtime.preview_dirty = true;
        return;
    }
    let Some(backdrop) = backdrop.as_ref().and_then(surface_to_pixels) else {
        return;
    };
    let Some((source_card, card_scale)) = preview_card(runtime) else {
        return;
    };
    // The worker retains its own Cairo surface until the snapshot changes.
    let card = if runtime.worker_card_revision == Some(runtime.card_revision) {
        None
    } else {
        let Some(pixels) = surface_to_pixels(source_card) else {
            return;
        };
        Some(pixels)
    };
    let mark = &runtime.motion.watermark;
    let watermark = match runtime
        .watermark_surface
        .as_ref()
        .filter(|_| mark.enabled && mark.mode.uses_image())
    {
        Some(surface) => {
            let Some(pixels) = surface_to_pixels(surface) else {
                return;
            };
            Some(pixels)
        }
        None => None,
    };
    if runtime.preview_tx.is_none() {
        let (tx, jobs) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut card = None;
            while let Ok(job) = jobs.recv() {
                if results.send(render_preview_job(job, &mut card)).is_err() {
                    break;
                }
            }
        });
        runtime.preview_tx = Some(tx);
        runtime.preview_rx = Some(rx);
    }
    let Some(tx) = runtime.preview_tx.as_ref() else {
        return;
    };
    let job = PreviewJob {
        width,
        height,
        time,
        live_preview: live,
        card_scale,
        density: runtime.preview_density,
        content_gen: gen,
        backdrop,
        card,
        motion: preview_motion(runtime).into_owned(),
        watermark,
    };
    if tx.send(job).is_ok() {
        runtime.worker_card_revision = Some(runtime.card_revision);
        runtime.preview_busy = true;
    } else {
        runtime.preview_tx = None;
        runtime.worker_card_revision = None;
    }
    runtime.preview_dirty = false;
}

/// Schedule a composite from outside a draw (the timer poll uses this after
/// a frame lands while newer input arrived mid-flight).
pub(super) fn schedule_preview_job(runtime: &Rc<RefCell<MotionRuntime>>, prefers_dark: bool) {
    let (width, height) = {
        let mut runtime = runtime.borrow_mut();
        if runtime.live_preview || runtime.playing {
            return;
        }
        if runtime.preview_busy {
            runtime.preview_dirty = true;
            return;
        }
        match runtime.preview_frame.as_ref() {
            Some(frame) => (frame.width, frame.height),
            None => return,
        }
    };
    let backdrop = {
        let mut guard = runtime.borrow_mut();
        cached_backdrop(&mut guard, width, height, prefers_dark)
    };
    let mut runtime = runtime.borrow_mut();
    let time = preview_time(&runtime);
    let live = runtime.live_preview || runtime.playing;
    let gen = runtime.preview_content_gen;
    if preview_cache_hit(
        runtime.preview_frame.as_ref(),
        width,
        height,
        time,
        live,
        gen,
    ) {
        return;
    }
    schedule_preview_job_locked(&mut runtime, width, height, time, live, gen, backdrop);
}

/// Drain finished composites: store the latest, then re-render if input kept
/// moving mid-flight. Runs on the UI thread from the existing tick.
pub(super) fn poll_preview_results(
    runtime: &Rc<RefCell<MotionRuntime>>,
    preview: &gtk4::DrawingArea,
    prefers_dark: bool,
) {
    let mut finished = false;
    {
        let mut runtime = runtime.borrow_mut();
        let mut last = None;
        if let Some(rx) = runtime.preview_rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(frame) => last = Some(frame),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        runtime.preview_tx = None;
                        runtime.preview_rx = None;
                        runtime.worker_card_revision = None;
                        runtime.preview_busy = false;
                        break;
                    }
                }
            }
        }
        if let Some(last) = last {
            match last {
                Some(result) => {
                    if preview_result_is_current(&runtime, &result) {
                        if let Some(surface) = surface_from_pixels(super::session::PreviewPixels {
                            width: result.width,
                            height: result.height,
                            stride: result.stride,
                            bytes: result.bytes,
                        }) {
                            runtime.preview_frame = Some(super::session::PreviewFrame {
                                width: result.width,
                                height: result.height,
                                time: result.time,
                                live_preview: result.live_preview,
                                content_gen: result.content_gen,
                                surface,
                            });
                            finished = true;
                        }
                    }
                }
                // Render failure unblocks the slot; the next draw retries.
                None => {
                    runtime.worker_card_revision = None;
                    runtime.preview_dirty = false;
                }
            }
            runtime.preview_busy = false;
        }
    }
    if finished {
        preview.queue_draw();
    }
    let dirty = runtime.borrow().preview_dirty;
    if dirty {
        runtime.borrow_mut().preview_dirty = false;
        schedule_preview_job(runtime, prefers_dark);
    }
}

fn preview_result_is_current(
    runtime: &MotionRuntime,
    result: &super::session::PreviewResult,
) -> bool {
    let advancing_edit_frame = (runtime.pending_auto_preview.is_some() || runtime.preview_dirty)
        && result.content_gen < runtime.preview_content_gen
        && runtime
            .preview_frame
            .as_ref()
            .is_some_and(|cached| result.content_gen > cached.content_gen);
    if (result.content_gen != runtime.preview_content_gen && !advancing_edit_frame)
        || runtime.live_preview
        || runtime.playing
    {
        return false;
    }
    let Some(cached) = runtime.preview_frame.as_ref() else {
        return true;
    };
    if cached.width != result.width || cached.height != result.height {
        return false;
    }
    let time = preview_time(runtime);
    if cached.live_preview && result.time.to_bits() != time.to_bits() {
        return false;
    }
    !preview_cache_hit(
        Some(cached),
        result.width,
        result.height,
        time,
        false,
        runtime.preview_content_gen,
    ) || (result.time.to_bits() == time.to_bits() && !result.live_preview)
}

/// The worker body: rebuild surfaces from the transferred pixels, composite,
/// and hand pixel bytes back. Pure: same inputs always produce the same
/// pixels, which is what the test pins.
fn render_preview_job(
    job: PreviewJob,
    cached_card: &mut Option<ImageSurface>,
) -> Option<super::session::PreviewResult> {
    if let Some(pixels) = job.card {
        *cached_card = surface_from_pixels(pixels);
    }
    let card = cached_card.as_ref()?;
    let backdrop = surface_from_pixels(job.backdrop)?;
    let watermark = match job.watermark {
        Some(pixels) => Some(surface_from_pixels(pixels)?),
        None => None,
    };
    let inputs = PreviewInputs {
        width: job.width,
        height: job.height,
        time: job.time,
        live_preview: job.live_preview,
        card_scale: job.card_scale,
        density: job.density,
        backdrop: &backdrop,
        card,
        motion: &job.motion,
        watermark: watermark.as_ref(),
        drag_offset: None,
    };
    let surface = composite_preview_frame(&inputs)?;
    surface.flush();
    let mut surface = surface;
    let stride = surface.stride();
    let bytes = surface.data().ok()?.to_vec();
    Some(super::session::PreviewResult {
        width: job.width,
        height: job.height,
        time: job.time,
        live_preview: job.live_preview,
        content_gen: job.content_gen,
        stride,
        bytes,
    })
}

/// The shared compositor: backdrop blit plus the animated foreground.
/// Pure: same inputs always produce the same pixels, which is what the test
/// pins. Both the worker and the inline first frame call it.
fn composite_preview_frame(inputs: &PreviewInputs<'_>) -> Option<ImageSurface> {
    let frame =
        ImageSurface::create(Format::ARgb32, inputs.width.max(1), inputs.height.max(1)).ok()?;
    let context = Context::new(&frame).ok()?;
    context.set_source_surface(inputs.backdrop, 0.0, 0.0).ok()?;
    context.paint().ok()?;
    super::super::motion_render::draw_motion_foreground(
        &context,
        inputs.width,
        inputs.height,
        inputs.card,
        inputs.motion,
        inputs.watermark,
        inputs.time,
        true,
        inputs.live_preview,
        inputs.card_scale,
        inputs.density,
        inputs.drag_offset,
    );
    frame.flush();
    Some(frame)
}

fn blit_preview_frame(context: &Context, width: i32, height: i32, surface: &ImageSurface) {
    let _ = context.save();
    let (sw, sh) = (
        f64::from(surface.width().max(1)),
        f64::from(surface.height().max(1)),
    );
    // A resize mid-flight leaves a stale-size frame. Never stretch it: scale
    // uniformly (contain) and center so the whole composition stays visible instead of
    // distorting the card while the fresh composite renders.
    if surface.width() != width.max(1) || surface.height() != height.max(1) {
        let scale = (f64::from(width.max(1)) / sw).min(f64::from(height.max(1)) / sh);
        let dx = (f64::from(width.max(1)) - sw * scale) * 0.5;
        let dy = (f64::from(height.max(1)) - sh * scale) * 0.5;
        context.translate(dx, dy);
        context.scale(scale, scale);
    }
    context.set_source_surface(surface, 0.0, 0.0).ok();
    context.paint().ok();
    let _ = context.restore();
}

fn cached_backdrop(
    runtime: &mut MotionRuntime,
    width: i32,
    height: i32,
    prefers_dark: bool,
) -> Option<ImageSurface> {
    let width = width.max(1);
    let height = height.max(1);
    let source = match (runtime.card_preview.as_ref(), runtime.card.as_ref()) {
        (Some(preview), _) => Some(motion_source_size(preview, runtime.card_scale)),
        (None, Some(card)) => Some(motion_source_size(card, 1.0)),
        _ => None,
    };
    let canvas = source.map(|(w, h)| {
        let composition = motion_canvas(w, h, &runtime.motion.appearance, &runtime.motion.frame);
        (composition.canvas_width, composition.canvas_height)
    });
    let (canvas_w, canvas_h) = canvas.unwrap_or((f64::from(width), f64::from(height)));
    let scene_rect =
        motion_preview_scene_rect(f64::from(width), f64::from(height), canvas_w, canvas_h);
    let stale = runtime.backdrop_cache.as_ref().is_none_or(|cache| {
        cache.width != width
            || cache.height != height
            || cache.prefers_dark != prefers_dark
            || cache.scene_rect != scene_rect
            || !same_backdrop_appearance(&cache.appearance, &runtime.motion.appearance)
    });
    if stale {
        let surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
        let context = Context::new(&surface).ok()?;
        super::super::motion_render::paint_scene_background_with_gradient_drag(
            &context,
            width,
            height,
            &runtime.motion,
            runtime.background_surface.as_ref(),
            true,
            canvas,
            runtime.gradient_drag_active,
            runtime.preview_density,
        );
        surface.flush();
        runtime.backdrop_cache = Some(super::session::MotionBackdropCache {
            width,
            height,
            prefers_dark,
            scene_rect,
            appearance: runtime.motion.appearance.clone(),
            surface,
        });
    }
    runtime
        .backdrop_cache
        .as_ref()
        .map(|cache| cache.surface.clone())
}

/// Card styling (padding, border, and shadow) is composited above the scene.
/// Do not evict a costly blurred background just because one of those controls
/// changes while it is being dragged.
pub(in crate::capture::editor::window) fn same_backdrop_appearance(
    a: &MotionAppearance,
    b: &MotionAppearance,
) -> bool {
    a.background_fill_type == b.background_fill_type
        && a.background_color == b.background_color
        && a.gradient == b.gradient
        && a.wallpaper_image_name == b.wallpaper_image_name
        && a.custom_background_image == b.custom_background_image
        && a.background_blur == b.background_blur
        && a.background_noise == b.background_noise
}

/// Hover frame for the preview, or `None` to stay on the playhead.
/// Motions play on their allocated clip span only: hovering empty lane space
/// next to a clip (or the other lane's gap) never fakes a motion preview.
pub(super) fn hover_preview_frame(
    motion: &MotionState,
    hover_time: Option<f64>,
    hover_track: Option<MotionHoverTrack>,
    playing: bool,
) -> Option<f64> {
    if playing {
        return None;
    }
    let hover = hover_time?;
    let over_clip = match hover_track? {
        MotionHoverTrack::Motion => motion.segment_index_at(hover).is_some(),
        MotionHoverTrack::Text => motion.text_index_at(hover).is_some(),
    };
    over_clip.then_some(hover)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_preview_surfaces_can_be_copied_for_the_worker() {
        let surface = ImageSurface::create(Format::ARgb32, 8, 8).unwrap();
        let context = Context::new(&surface).unwrap();
        context.set_source_rgb(0.2, 0.5, 0.8);
        context.paint().unwrap();
        let shared = surface.clone();
        let pixels = surface_to_pixels(&shared).expect("copy a cached shared surface");
        let original_bytes = pixels.bytes.clone();
        let restored = surface_from_pixels(pixels).unwrap();
        surface
            .with_data(|original| assert_eq!(original, original_bytes))
            .unwrap();
        restored
            .with_data(|copy| assert_eq!(copy, original_bytes))
            .unwrap();
    }

    #[test]
    fn empty_title_hint_is_only_visible_in_the_paused_editor() {
        let session = super::super::session::MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        let index = runtime.motion.add_text_at(0.0).unwrap();
        runtime.motion.selected_text = Some(index);
        runtime.motion.set_selected_text_value(String::new());
        assert_eq!(preview_motion(&runtime).text_segments[index].text, "Aa");
        assert!(runtime.motion.text_segments[index].text.is_empty());
        runtime.playing = true;
        assert!(preview_motion(&runtime).text_segments[index]
            .text
            .is_empty());
    }

    #[test]
    fn hover_worker_starts_with_cached_shared_surfaces() {
        let session = super::super::session::MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        let card = ImageSurface::create(Format::ARgb32, 16, 12).unwrap();
        runtime.card = Some(card.clone());
        let backdrop = ImageSurface::create(Format::ARgb32, 32, 24).unwrap();
        let shared_backdrop = backdrop.clone();
        schedule_preview_job_locked(&mut runtime, 32, 24, 0.4, false, 0, Some(shared_backdrop));
        assert!(
            runtime.preview_busy,
            "shared textures must not prevent scheduling"
        );
        let result = runtime
            .preview_rx
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .expect("worker renders a frame");
        assert_eq!(result.time, 0.4);
        assert_eq!((result.width, result.height), (32, 24));

        // Subsequent requests carry no card bytes. The persistent worker
        // must still be able to render the next playhead position.
        runtime.preview_busy = false;
        schedule_preview_job_locked(&mut runtime, 32, 24, 0.6, false, 0, Some(backdrop));
        let next = runtime
            .preview_rx
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .expect("worker retains the source card");
        assert_eq!(next.time, 0.6);
    }

    #[test]
    fn playback_reuses_only_identical_unanimated_frames() {
        use crate::capture::editor::window::motion_render::same_held_pose;
        use crate::recording::editor::model::MotionEdgeAnimation;

        let mut motion = MotionState::default();
        motion.motion_blur_settings.enabled = false;
        motion.enter_animation = MotionEdgeAnimation::None;
        motion.exit_animation = MotionEdgeAnimation::None;
        assert!(same_held_pose(&motion, 0.0, 0.1));
        motion.enter_animation = MotionEdgeAnimation::Fade;
        assert!(!same_held_pose(&motion, 0.0, 0.1));
        motion.enter_animation = MotionEdgeAnimation::None;
        let index = motion.add_text_at(0.0).unwrap();
        motion.text_segments[index].text = "Title".into();
        assert!(!same_held_pose(&motion, 0.0, 0.1));
        motion.text_segments[index].format.free_position = false;
        motion.text_segments[index].start = 0.4;
        motion.text_segments[index].end = 2.0;
        assert!(!same_held_pose(&motion, 0.1, 0.2));
        assert!(!same_held_pose(&motion, 2.1, 2.2));
        assert!(same_held_pose(&motion, 3.0, 3.1));
        motion.text_segments[index].format.free_position = true;
        motion.text_segments[index].end = 0.5;
        assert!(!same_held_pose(&motion, 0.1, 0.6));
    }

    #[test]
    fn busy_hover_requests_only_mark_the_latest_input_dirty() {
        let session = super::super::session::MotionSession::new(true, 0.0);
        session.runtime.borrow_mut().preview_busy = true;
        schedule_preview_job(&session.runtime, true);
        let runtime = session.runtime.borrow();
        assert!(runtime.preview_dirty);
        assert!(runtime.backdrop_cache.is_none());
        assert!(runtime.preview_tx.is_none());
    }

    #[test]
    fn hover_worker_schedules_the_latest_coalesced_pointer_position() {
        let session = super::super::session::MotionSession::new(true, 0.0);
        {
            let mut runtime = session.runtime.borrow_mut();
            runtime.card = Some(ImageSurface::create(Format::ARgb32, 16, 12).unwrap());
            runtime.motion.add_segment_at(0.0).unwrap();
            runtime.hover_track = Some(MotionHoverTrack::Motion);
            runtime.preview_frame = Some(super::super::session::PreviewFrame {
                width: 32,
                height: 24,
                time: 0.0,
                live_preview: false,
                content_gen: 0,
                surface: ImageSurface::create(Format::ARgb32, 32, 24).unwrap(),
            });
            for time in [0.2, 0.4, 0.6] {
                runtime.hover_time = Some(time);
                runtime.preview_dirty = true;
            }
        }
        schedule_preview_job(&session.runtime, true);
        let runtime = session.runtime.borrow();
        let result = runtime
            .preview_rx
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(result.time, 0.6);
    }

    #[test]
    fn backward_hover_results_land_without_overwriting_live_or_exact_frames() {
        let session = super::super::session::MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        runtime.motion.add_segment_at(0.0).unwrap();
        runtime.hover_track = Some(MotionHoverTrack::Motion);
        runtime.hover_time = Some(0.25);
        runtime.preview_frame = Some(super::super::session::PreviewFrame {
            width: 32,
            height: 24,
            time: 0.8,
            live_preview: false,
            content_gen: 0,
            surface: ImageSurface::create(Format::ARgb32, 32, 24).unwrap(),
        });
        let mut result = super::super::session::PreviewResult {
            width: 32,
            height: 24,
            time: 0.5,
            live_preview: false,
            content_gen: 0,
            stride: 128,
            bytes: Vec::new(),
        };
        assert!(preview_result_is_current(&runtime, &result));
        runtime.playing = true;
        assert!(!preview_result_is_current(&runtime, &result));
        runtime.playing = false;
        runtime.live_preview = true;
        assert!(!preview_result_is_current(&runtime, &result));
        runtime.live_preview = false;
        runtime.preview_frame.as_mut().unwrap().live_preview = true;
        assert!(!preview_result_is_current(&runtime, &result));
        runtime.preview_frame.as_mut().unwrap().live_preview = false;
        runtime.preview_frame.as_mut().unwrap().time = 0.25;
        assert!(!preview_result_is_current(&runtime, &result));
        result.time = 0.25;
        assert!(preview_result_is_current(&runtime, &result));
        result.content_gen = 1;
        assert!(!preview_result_is_current(&runtime, &result));
        result.content_gen = 0;
        result.width = 40;
        assert!(!preview_result_is_current(&runtime, &result));
    }

    #[test]
    fn transform_edit_frames_advance_even_when_input_overtakes_the_worker() {
        use super::super::session::AutoPreviewLane;

        let session = super::super::session::MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        runtime.motion.add_segment_at(0.0).unwrap();
        runtime.preview_content_gen = 3;
        runtime.queue_auto_preview(
            AutoPreviewLane::Motion,
            0.0,
            0.5,
            0.4,
            std::time::Instant::now(),
        );
        runtime.preview_frame = Some(super::super::session::PreviewFrame {
            width: 32,
            height: 24,
            time: 0.4,
            live_preview: false,
            content_gen: 1,
            surface: ImageSurface::create(Format::ARgb32, 32, 24).unwrap(),
        });
        let mut result = super::super::session::PreviewResult {
            width: 32,
            height: 24,
            time: 0.4,
            live_preview: false,
            content_gen: 2,
            stride: 128,
            bytes: Vec::new(),
        };
        assert!(preview_result_is_current(&runtime, &result));
        result.content_gen = 1;
        assert!(!preview_result_is_current(&runtime, &result));
        result.content_gen = 2;
        runtime.playing = true;
        assert!(!preview_result_is_current(&runtime, &result));
        runtime.playing = false;
        runtime.cancel_auto_preview();
        assert!(!preview_result_is_current(&runtime, &result));
        runtime.preview_dirty = true;
        assert!(preview_result_is_current(&runtime, &result));
    }

    #[test]
    fn hover_preview_only_plays_directly_over_a_clip() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).expect("motion clip");
        // Directly over the motion clip: hover frame wins, playhead untouched.
        assert_eq!(
            hover_preview_frame(&motion, Some(0.5), Some(MotionHoverTrack::Motion), false),
            Some(0.5)
        );
        // Empty lane space next to the clip: no fake motion preview.
        assert_eq!(
            hover_preview_frame(&motion, Some(3.0), Some(MotionHoverTrack::Motion), false),
            None
        );
        // Playback always owns the preview.
        assert_eq!(
            hover_preview_frame(&motion, Some(0.5), Some(MotionHoverTrack::Motion), true),
            None
        );
        // A motion time under a text-lane hover stays on the playhead.
        assert_eq!(
            hover_preview_frame(&motion, Some(0.5), Some(MotionHoverTrack::Text), false),
            None
        );
        motion.add_text_at(4.0).expect("text clip");
        assert_eq!(
            hover_preview_frame(&motion, Some(4.5), Some(MotionHoverTrack::Text), false),
            Some(4.5)
        );
    }

    #[test]
    fn card_styling_keeps_the_cached_backdrop_valid() {
        let original = MotionAppearance::default();
        let mut styled = original.clone();
        styled.background_padding = 24.0;
        styled.border_radius = 18.0;
        styled.border_thickness = 2.0;
        styled.shadow_opacity = 0.75;
        styled.shadow_blur = 32.0;
        styled.shadow_position = (14.0, -8.0);

        assert!(same_backdrop_appearance(&original, &styled));

        styled.background_noise = 0.2;
        assert!(!same_backdrop_appearance(&original, &styled));
    }

    fn preview_canvas(card: &ImageSurface, motion: &MotionState) -> (f64, f64) {
        let (source_w, source_h) = motion_source_size(card, 1.0);
        let canvas = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
        (canvas.canvas_width, canvas.canvas_height)
    }

    #[test]
    fn background_thread_composite_matches_the_direct_frame() {
        use crate::capture::editor::window::motion_render;
        use crate::recording::editor::model::MotionBackgroundFillType;

        let card = ImageSurface::create(Format::ARgb32, 64, 48).unwrap();
        {
            let context = Context::new(&card).unwrap();
            context.set_source_rgb(0.2, 0.5, 0.8);
            context.paint().unwrap();
        }
        card.flush();
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).expect("motion clip");
        motion.appearance.background_fill_type = MotionBackgroundFillType::Color;

        let backdrop = ImageSurface::create(Format::ARgb32, 160, 120).unwrap();
        {
            let context = Context::new(&backdrop).unwrap();
            motion_render::draw_motion_backdrop(
                &context,
                160,
                120,
                &motion,
                None,
                true,
                true,
                Some(preview_canvas(&card, &motion)),
                1.0,
            );
        }
        backdrop.flush();

        // Pixel round-trip across the thread boundary must be lossless.
        let mut card = card;
        let round_tripped = surface_from_pixels(surface_to_pixels(&card).unwrap()).unwrap();
        let mut round_tripped = round_tripped;
        round_tripped.flush();
        assert_eq!(
            round_tripped.data().unwrap().to_vec(),
            card.data().unwrap().to_vec()
        );

        let inputs = PreviewInputs {
            width: 160,
            height: 120,
            time: 0.4,
            live_preview: false,
            card_scale: 1.0,
            density: 1.0,
            backdrop: &backdrop,
            card: &card,
            motion: &motion,
            watermark: None,
            drag_offset: None,
        };
        let threaded = composite_preview_frame(&inputs).expect("worker composite");

        let direct = ImageSurface::create(Format::ARgb32, 160, 120).unwrap();
        {
            let context = Context::new(&direct).unwrap();
            motion_render::draw_motion_frame(
                &context, 160, 120, &card, &motion, None, None, 0.4, true, true, false, 1.0,
            );
        }
        let mut threaded = threaded;
        let mut direct = direct;
        threaded.flush();
        direct.flush();
        assert_eq!(
            threaded.data().unwrap().to_vec(),
            direct.data().unwrap().to_vec(),
            "the threaded frame must pixel-match the old synchronous paint"
        );
    }

    #[test]
    fn preview_cache_key_tracks_size_time_mode_and_content() {
        let surface = ImageSurface::create(Format::ARgb32, 4, 4).unwrap();
        let frame = super::super::session::PreviewFrame {
            width: 160,
            height: 120,
            time: 0.5,
            live_preview: false,
            content_gen: 3,
            surface,
        };
        assert!(preview_cache_hit(Some(&frame), 160, 120, 0.5, false, 3));
        assert!(!preview_cache_hit(Some(&frame), 160, 120, 0.5001, false, 3));
        assert!(!preview_cache_hit(Some(&frame), 160, 120, 0.5, true, 3));
        assert!(!preview_cache_hit(Some(&frame), 160, 120, 0.5, false, 4));
        assert!(!preview_cache_hit(Some(&frame), 161, 120, 0.5, false, 3));
        assert!(!preview_cache_hit(None, 160, 120, 0.5, false, 3));
    }
}
