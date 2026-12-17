/// Keep the interactive card tessellation identical to the export renderer.
///
/// Ease edits immediately replay a Motion segment. Previously that replay
/// selected a coarse mesh (and changed it again once the scale passed 1.75x),
/// so the perspective approximation visibly rippled even though the only
/// property being edited was timing.
pub(super) const CARD_MESH_DIVISIONS: usize = 8;

/// Subframe mesh density for temporal accumulation. Subframes are averaged,
/// so their individual mesh error is divided by the sample count; the coarser
/// grid keeps the accumulation affordable without a visible difference.
const MOTION_BLUR_MESH_DIVISIONS: usize = 4;

/// Long-edge cap for the card texture the interactive preview samples from.
/// The preview never draws the card larger than its scene panel, so sampling a
/// multi-megapixel source down to that panel dominated scrub frame time.
/// Export keeps the full-resolution card.
pub const PREVIEW_CARD_MAX_EDGE: i32 = 4096;

/// Build the downscaled card texture used by the editor preview. Returns the
/// surface and the pixel scale applied to it; callers pass the scale through
/// to the renderer so card-space values (corner radius, title size) stay
/// visually identical to the full-resolution export.
pub fn scaled_card_preview(card: &ImageSurface) -> Option<(ImageSurface, f64)> {
    scaled_card_texture(card, PREVIEW_CARD_MAX_EDGE)
}

pub(super) fn scaled_card_texture(
    card: &ImageSurface,
    max_edge: i32,
) -> Option<(ImageSurface, f64)> {
    let (width, height) = (card.width(), card.height());
    if width < 1 || height < 1 {
        return None;
    }
    let long_edge = f64::from(width.max(height));
    if long_edge <= f64::from(max_edge) {
        return None;
    }
    let factor = f64::from(max_edge) / long_edge;
    if f64::from(width.min(height)) * factor < 16.0 {
        return None;
    }
    let preview_w = ((f64::from(width) * factor).round() as i32).max(1);
    let preview_h = ((f64::from(height) * factor).round() as i32).max(1);
    let surface = ImageSurface::create(Format::ARgb32, preview_w, preview_h).ok()?;
    {
        let context = Context::new(&surface).ok()?;
        context.scale(
            f64::from(preview_w) / f64::from(width),
            f64::from(preview_h) / f64::from(height),
        );
        context.set_source_surface(card, 0.0, 0.0).ok()?;
        context.source().set_filter(Filter::Good);
        context.paint().ok()?;
    }
    surface.flush();
    Some((surface, f64::from(preview_w) / f64::from(width)))
}

#[cfg(test)]
pub fn draw_motion_frame(
    context: &Context,
    width: i32,
    height: i32,
    surface: &ImageSurface,
    motion: &MotionState,
    background_surface: Option<&ImageSurface>,
    watermark_surface: Option<&ImageSurface>,
    time: f64,
    checkerboard: bool,
    prefers_dark: bool,
    live_preview: bool,
    card_scale: f64,
) {
    let (source_w, source_h) = motion_source_size(surface, card_scale);
    let canvas = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
    draw_motion_backdrop(
        context,
        width,
        height,
        motion,
        background_surface,
        checkerboard,
        prefers_dark,
        Some((canvas.canvas_width, canvas.canvas_height)),
        1.0,
    );
    draw_motion_foreground(
        context,
        width,
        height,
        surface,
        motion,
        watermark_surface,
        time,
        checkerboard,
        live_preview,
        card_scale,
        1.0,
        None,
    );
}

/// Paint the scene layer shared by the static Motion preview and playback
/// frames. The editor caches this output while its Appearance is unchanged.
/// `canvas` is the composition canvas the caller laid the still out in, so
/// the backdrop clips to exactly the scene the foreground stage uses.
pub(super) fn draw_motion_backdrop(
    context: &Context,
    width: i32,
    height: i32,
    motion: &MotionState,
    background_surface: Option<&ImageSurface>,
    checkerboard: bool,
    prefers_dark: bool,
    canvas: Option<(f64, f64)>,
    density: f64,
) {
    paint_backdrop(
        context,
        width,
        height,
        motion,
        background_surface,
        checkerboard,
        prefers_dark,
        canvas,
        density,
    );
}

/// During a hold the overlay clock still advances, but the scene pixels
/// don't. Be conservative about any layer that samples more than the pose.
pub(super) fn same_held_pose(motion: &MotionState, from: f64, to: f64) -> bool {
    // Outside titles start reframing the card before their first glyph and
    // keep it moving after their last, including bridges between titles.
    let visible_text = |time: f64| {
        motion.text_segments.iter().any(|line| {
            let margin = if line.format.free_position { 0.0 } else { OUTSIDE_CARD_EASE };
            time >= line.start - margin && time <= line.end + margin
        })
    };
    motion.motion_blur_settings.exposure_seconds(f64::from(MOTION_EXPORT_FPS)) == 0.0
        && edge_animation_at(motion, from).is_none()
        && edge_animation_at(motion, to).is_none()
        && !visible_text(from)
        && !visible_text(to)
        && motion.sample(from) == motion.sample(to)
        && motion.zoom_anchor_at(from) == motion.zoom_anchor_at(to)
}

/// Paint the animated layers over an already-prepared Motion backdrop.
/// Keeping this separate lets the interactive editor avoid regenerating an
/// unchanged wallpaper, blur, checkerboard, or noise field on every frame.
/// `drag_offset` positions the card and leaves the title to the drag overlay
/// while the card still reflows around it.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_motion_foreground(
    context: &Context,
    width: i32,
    height: i32,
    surface: &ImageSurface,
    motion: &MotionState,
    watermark_surface: Option<&ImageSurface>,
    time: f64,
    checkerboard: bool,
    live_preview: bool,
    card_scale: f64,
    density: f64,
    drag_offset: Option<(f64, f64)>,
) {
    let stage = if checkerboard {
        let (source_w, source_h) = motion_source_size(surface, card_scale);
        let composition = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
        MotionStage::preview(
            f64::from(width),
            f64::from(height),
            composition.canvas_width,
            composition.canvas_height,
        )
    } else {
        MotionStage::frame(f64::from(width), f64::from(height))
    };
    paint_motion_foreground(
        context,
        width,
        height,
        stage,
        surface,
        motion,
        watermark_surface,
        time,
        checkerboard,
        live_preview,
        card_scale,
        None,
        density,
        drag_offset,
    );
}

/// The Motion foreground at output resolution, shared by the MP4 export and
/// the free Motion comparison. The composition fills the output frame.
pub(super) fn draw_motion_output_foreground(
    context: &Context,
    width: i32,
    height: i32,
    surface: &ImageSurface,
    motion: &MotionState,
    watermark_surface: Option<&ImageSurface>,
    time: f64,
    card_scale: f64,
) {
    paint_motion_foreground(
        context,
        width,
        height,
        MotionStage::output(f64::from(width), f64::from(height)),
        surface,
        motion,
        watermark_surface,
        time,
        false,
        false,
        card_scale,
        None,
        1.0,
        None,
    );
}

/// The full Motion frame at output resolution: the backdrop and the output
/// foreground, painted the way the MP4 export paints each of its frames.
pub(super) fn draw_motion_output_frame(
    context: &Context,
    width: i32,
    height: i32,
    surface: &ImageSurface,
    motion: &MotionState,
    background_surface: Option<&ImageSurface>,
    watermark_surface: Option<&ImageSurface>,
    time: f64,
    prefers_dark: bool,
    card_scale: f64,
) {
    let (source_w, source_h) = motion_source_size(surface, card_scale);
    let canvas = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
    draw_motion_backdrop(
        context,
        width,
        height,
        motion,
        background_surface,
        false,
        prefers_dark,
        Some((canvas.canvas_width, canvas.canvas_height)),
        1.0,
    );
    draw_motion_output_foreground(
        context,
        width,
        height,
        surface,
        motion,
        watermark_surface,
        time,
        card_scale,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_motion_foreground(
    context: &Context,
    width: i32,
    height: i32,
    stage: MotionStage,
    surface: &ImageSurface,
    motion: &MotionState,
    watermark_surface: Option<&ImageSurface>,
    time: f64,
    checkerboard: bool,
    live_preview: bool,
    card_scale: f64,
    fixed_pose: Option<MotionTransform>,
    density: f64,
    drag_offset: Option<(f64, f64)>,
) {
    let (source_w, source_h) = motion_source_size(surface, card_scale);
    let composition = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
    let _ = context.save();
    if checkerboard {
        rounded_rectangle(
            context,
            stage.center_x - stage.bounds_w * 0.5,
            stage.center_y - stage.bounds_h * 0.5,
            stage.bounds_w,
            stage.bounds_h,
            PREVIEW_CANVAS_RADIUS * density,
        );
    } else {
        context.rectangle(
            stage.center_x - stage.bounds_w * 0.5,
            stage.center_y - stage.bounds_h * 0.5,
            stage.bounds_w,
            stage.bounds_h,
        );
    }
    context.clip();
    let current_transform = fixed_pose.unwrap_or_else(|| motion.sample(time));
    let current_anchor = motion.zoom_anchor_at(time);
    // The editor preview draws a downscaled card texture into a panel-sized
    // canvas. Cairo's Good filter convolves the source on every downscale,
    // and that dominated scrub frame time (tens of milliseconds a frame);
    // Bilinear keeps playback and scrubbing cheap. A paused still is not
    // scrubbing, so it keeps the high-quality filter to match the Static
    // canvas — annotations must not go soft just from entering Motion.
    // Pressing play may pop sharpness slightly; that is cheaper than a
    // permanently soft still. Export (checkerboard = false) always uses Good.
    let card_filter = if checkerboard && live_preview {
        Filter::Bilinear
    } else if checkerboard
        && current_transform.rotation_x.abs()
            + current_transform.rotation_y.abs()
            + current_transform.rotation_z.abs()
            < 0.05
    {
        Filter::Best
    } else {
        Filter::Good
    };
    // The card is drawn as a triangle mesh that approximates the perspective
    // warp. Its resolution must not depend on playhead scale: Ease edits
    // replay the segment, and a changing grid makes an otherwise smooth
    // timing curve look like a wave. Use the same stable density as export.
    let mesh_div = CARD_MESH_DIVISIONS;
    let surface_long = f64::from(surface.width().max(surface.height()).max(1));
    let radius = motion.appearance.border_radius * surface_long / 400.0;
    let rounded = if live_preview {
        rounded_preview_texture(surface, radius)
    } else {
        rounded_motion_surface(surface, radius)
    };
    let card_surface = rounded.as_ref().unwrap_or(surface);
    let text_group = if drag_offset.is_none() {
        outside_text_layout_at(context, stage, motion, time, composition)
    } else {
        None
    };
    let card_stage = match drag_offset {
        Some((dx, dy)) => MotionStage {
            center_x: stage.center_x + dx * stage.bounds_w,
            center_y: stage.center_y + dy * stage.bounds_h,
            ..stage
        },
        None => outside_card_stage(context, stage, motion, time, composition, text_group.as_ref()),
    };
    let card_layout = CardLayout::new(composition, card_stage, current_transform, current_anchor);
    // True motion blur is the average of every instant of the exposure.
    // Cairo has no CIMotionBlur/CIZoomBlur, so ApexShot reaches the same
    // result with temporal accumulation: the card is rendered at a dense set
    // of times across the exposure window and the subframes are averaged.
    // The recovered schema and bounds remain shared with the source app.
    let frame_rate = f64::from(MOTION_EXPORT_FPS);
    let blur_settings = motion.motion_blur_settings.clamped();
    let exposure = blur_settings.exposure_seconds(frame_rate);
    let sample_offsets = if fixed_pose.is_none() && exposure > f64::EPSILON {
        let exposure_start = (time - exposure).max(0.0);
        let travel = card_corner_travel(
            card_layout,
            motion.sample(exposure_start),
            motion.zoom_anchor_at(exposure_start),
            current_transform,
            current_anchor,
        );
        blur_settings.temporal_offsets(
            frame_rate,
            travel,
            if live_preview {
                MotionBlurBudgetMode::LivePreviewPlayback
            } else {
                MotionBlurBudgetMode::FullQuality
            },
        )
    } else {
        Vec::new()
    };
    // The entrance/exit treatment wraps the card and its shadow only: titles
    // and the watermark stay on the scene while the card moves. A fixed pose
    // is a still comparison frame, not playback, so it keeps the settled card.
    let edge_animation = if fixed_pose.is_none() {
        edge_animation_at(motion, time)
    } else {
        None
    };
    let paint_card = || {
        let blurred = sample_offsets.len() > 1
            && paint_motion_blurred_card(
                context,
                width,
                height,
                card_surface,
                card_layout,
                motion,
                &sample_offsets,
                time,
                card_filter,
            );
        if !blurred {
            draw_transformed_card(
                context,
                card_surface,
                card_layout,
                &motion.appearance,
                1.0,
                mesh_div,
                card_filter,
            );
        }
    };
    match edge_animation {
        Some((effect, exit, progress)) => {
            paint_edge_animation(context, stage, effect, exit, progress, paint_card);
        }
        None => paint_card(),
    }
    if let Some(group) = &text_group {
        paint_outside_motion_text(context, card_layout, stage, motion, time, group);
    }
    if drag_offset.is_none() {
        for segment in &motion.text_segments {
            if segment.format.free_position {
                paint_free_motion_text(context, card_layout, segment, time);
            }
        }
    }
    // The watermark is a final canvas layer, including for older projects.
    // Never project it through the animated card or its entrance/exit pose.
    paint_canvas_watermark(context, stage, &motion.watermark, watermark_surface);
    context.restore().ok();
}

/// Average the moving card across its exposure window. Each subframe is
/// rendered opaque into a scratch buffer so mesh-clip seams never blend at
/// partial alpha, then folded into a running average with weight 1/(k+1) —
/// the classic accumulation-buffer temporal filter. Returns false when the
/// offscreen buffers cannot be allocated so the caller can fall back to the
/// sharp pose.
fn paint_motion_blurred_card(
    context: &Context,
    width: i32,
    height: i32,
    surface: &ImageSurface,
    base: CardLayout,
    motion: &MotionState,
    sample_offsets: &[f64],
    time: f64,
    filter: Filter,
) -> bool {
    // ponytail: two fresh buffers per blurred frame; cache them in the Motion
    // runtime if live playback ever drops frames to allocation churn.
    let (Ok(accum), Ok(scratch)) = (
        ImageSurface::create(Format::ARgb32, width.max(1), height.max(1)),
        ImageSurface::create(Format::ARgb32, width.max(1), height.max(1)),
    ) else {
        return false;
    };
    let (Ok(accum_context), Ok(scratch_context)) = (Context::new(&accum), Context::new(&scratch))
    else {
        return false;
    };
    // Draw oldest first and let each subframe blend the running mean by
    // 1/(k+1). A pixel the newest subframe alone covers is then attenuated by
    // every earlier draw, keeping frontier edges at their true exposure
    // fraction (1/N) instead of the first draw's full opacity.
    for (index, offset) in sample_offsets.iter().rev().enumerate() {
        let sample_t = (time + offset).max(0.0);
        scratch_context.set_operator(Operator::Clear);
        scratch_context.paint().ok();
        scratch_context.set_operator(Operator::Over);
        draw_transformed_card(
            &scratch_context,
            surface,
            base.with_pose(motion.sample(sample_t), motion.zoom_anchor_at(sample_t)),
            &motion.appearance,
            1.0,
            MOTION_BLUR_MESH_DIVISIONS,
            filter,
        );
        scratch.flush();
        accum_context.set_source_surface(&scratch, 0.0, 0.0).ok();
        // Running mean: after this paint the accumulation holds the average
        // of every subframe drawn so far.
        accum_context
            .paint_with_alpha(1.0 / (index as f64 + 1.0))
            .ok();
    }
    accum.flush();
    context.set_source_surface(&accum, 0.0, 0.0).ok();
    context.paint().ok();
    true
}
