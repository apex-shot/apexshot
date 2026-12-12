/// Entrance and exit card treatments live at the project's edges: the first
/// and last window fade, slide, zoom, or reveal the composed card while the
/// backdrop, titles, and watermark stay put.
const EDGE_ANIMATION_SECONDS: f64 = 0.6;

/// The card-only frame produced by one edge animation at a given progress.
#[derive(Clone, Copy)]
struct EdgeFrame {
    scale: f64,
    /// Translation as a fraction of the stage bounds.
    translate_x: f64,
    translate_y: f64,
    alpha: f64,
    /// `Reveal`'s centered clip as a fraction of the stage bounds.
    reveal: Option<f64>,
    /// `Focus`'s sampling resolution: 1.0 is sharp, lower values soften.
    soften: f64,
}

impl EdgeFrame {
    const IDENTITY: Self = Self {
        scale: 1.0,
        translate_x: 0.0,
        translate_y: 0.0,
        alpha: 1.0,
        reveal: None,
        soften: 1.0,
    };

    fn is_identity(self) -> bool {
        (self.scale - 1.0).abs() < 1e-9
            && self.translate_x.abs() < 1e-9
            && self.translate_y.abs() < 1e-9
            && (self.alpha - 1.0).abs() < 1e-9
            && self.reveal.is_none()
            && (self.soften - 1.0).abs() < 1e-9
    }
}

fn ease_edge_progress(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

/// A single overshoot, settling back to exactly 1.0 at the end of the window.
fn spring_edge_progress(progress: f64) -> f64 {
    if progress >= 1.0 {
        return 1.0;
    }
    let progress = progress.max(0.0);
    1.0 - (-6.0 * progress).exp() * (12.0 * progress).cos()
}

fn edge_frame(effect: MotionEdgeAnimation, exit: bool, progress: f64) -> EdgeFrame {
    let eased = ease_edge_progress(progress);
    let linear = progress.clamp(0.0, 1.0);
    let mut frame = EdgeFrame::IDENTITY;
    match effect {
        MotionEdgeAnimation::None => {}
        MotionEdgeAnimation::Fade => {
            frame.alpha = if exit { 1.0 - eased } else { eased };
        }
        MotionEdgeAnimation::Focus => {
            frame.alpha = if exit { 1.0 - eased } else { eased };
            frame.soften = if exit {
                1.0 - 0.75 * eased
            } else {
                0.25 + 0.75 * eased
            };
        }
        MotionEdgeAnimation::ZoomIn => {
            frame.scale = if exit {
                1.0 + 0.4 * eased
            } else {
                0.65 + 0.35 * eased
            };
        }
        MotionEdgeAnimation::ZoomOut => {
            frame.scale = if exit {
                1.0 - 0.35 * eased
            } else {
                1.4 - 0.4 * eased
            };
        }
        MotionEdgeAnimation::Left => {
            frame.translate_x = if exit { -eased } else { -1.0 + eased };
        }
        MotionEdgeAnimation::Right => {
            frame.translate_x = if exit { eased } else { 1.0 - eased };
        }
        MotionEdgeAnimation::Top => {
            frame.translate_y = if exit { -eased } else { -1.0 + eased };
        }
        MotionEdgeAnimation::Bottom => {
            frame.translate_y = if exit { eased } else { 1.0 - eased };
        }
        MotionEdgeAnimation::Rise => {
            frame.translate_y = if exit {
                -0.35 * eased
            } else {
                0.35 * (1.0 - eased)
            };
        }
        MotionEdgeAnimation::Drop => {
            frame.translate_y = if exit {
                0.35 * eased
            } else {
                -0.35 * (1.0 - eased)
            };
        }
        MotionEdgeAnimation::Pop => {
            let spring = spring_edge_progress(linear);
            frame.scale = if exit {
                1.0 - 0.4 * spring
            } else {
                0.6 + 0.4 * spring
            };
        }
        MotionEdgeAnimation::Emerge => {
            frame.scale = if exit {
                1.0 - 0.15 * eased
            } else {
                0.85 + 0.15 * eased
            };
            frame.translate_y = if exit {
                -0.08 * eased
            } else {
                0.08 * (1.0 - eased)
            };
            frame.alpha = if exit { 1.0 - eased } else { eased };
        }
        MotionEdgeAnimation::Reveal => {
            frame.reveal = Some(if exit { 1.0 - eased } else { eased });
        }
    }
    frame
}

/// The active card edge animation for the playhead, if the project has one.
/// The window is 0.6s with the last "window" and first "window" seconds
/// bounded to half a short project, so the two never overlap.
fn edge_animation_at(motion: &MotionState, time: f64) -> Option<(MotionEdgeAnimation, bool, f64)> {
    let duration = motion.duration.max(1e-6);
    let window = (duration * 0.5).min(EDGE_ANIMATION_SECONDS).max(1e-6);
    let time = time.clamp(0.0, duration);
    if motion.enter_animation != MotionEdgeAnimation::None && time <= window {
        return Some((motion.enter_animation, false, time / window));
    }
    if motion.exit_animation != MotionEdgeAnimation::None && time >= duration - window {
        return Some((
            motion.exit_animation,
            true,
            (time - (duration - window)) / window,
        ));
    }
    None
}

/// Paint `paint` under one card edge animation. `progress` is the elapsed
/// fraction of the window: an entrance runs from the effect's hidden start to
/// the normal card, an exit from the normal card to its hidden end.
///
/// Only the card (and its shadow) pass through this wrapper; callers paint the
/// backdrop, titles, and watermark outside it. The context is saved and
/// restored around the effect, and an identity frame paints directly so a
/// fully settled card is pixel-identical to an unanimated one.
pub(in crate::capture::editor::window) fn paint_edge_animation(
    cr: &gtk4::cairo::Context,
    stage: MotionStage,
    effect: MotionEdgeAnimation,
    exit: bool,
    progress: f64,
    paint: impl FnOnce(),
) {
    let frame = edge_frame(effect, exit, progress);
    if effect == MotionEdgeAnimation::None || frame.is_identity() {
        paint();
        return;
    }
    if frame.alpha <= 0.001 {
        return;
    }
    let _ = cr.save();
    if let Some(reveal) = frame.reveal {
        let width = (stage.bounds_w * reveal).max(0.0);
        let height = (stage.bounds_h * reveal).max(0.0);
        cr.rectangle(
            stage.center_x - width * 0.5,
            stage.center_y - height * 0.5,
            width,
            height,
        );
        cr.clip();
    }
    apply_edge_transform(cr, stage, frame);
    if (frame.soften - 1.0).abs() < 1e-9 {
        paint_edge_alpha(cr, frame.alpha, paint);
    } else {
        paint_edge_softened(cr, stage, frame, paint);
    }
    let _ = cr.restore();
}

fn apply_edge_transform(cr: &Context, stage: MotionStage, frame: EdgeFrame) {
    if (frame.scale - 1.0).abs() > 1e-9 {
        cr.translate(stage.center_x, stage.center_y);
        cr.scale(frame.scale, frame.scale);
        cr.translate(-stage.center_x, -stage.center_y);
    }
    if frame.translate_x != 0.0 || frame.translate_y != 0.0 {
        cr.translate(
            frame.translate_x * stage.bounds_w,
            frame.translate_y * stage.bounds_h,
        );
    }
}

fn paint_edge_alpha(cr: &Context, alpha: f64, paint: impl FnOnce()) {
    if alpha >= 0.999 {
        paint();
        return;
    }
    if alpha <= 0.001 {
        return;
    }
    cr.push_group();
    paint();
    let Ok(pattern) = cr.pop_group() else {
        return;
    };
    cr.set_source(&pattern).ok();
    cr.paint_with_alpha(alpha).ok();
}

/// `Focus`'s softening: render the card into a reduced raster and scale it
/// back up, then fade it. Only the effect's own window pays for the offscreen
/// surface.
fn paint_edge_softened(cr: &Context, stage: MotionStage, frame: EdgeFrame, paint: impl FnOnce()) {
    let factor = frame.soften.clamp(0.05, 1.0);
    if factor >= 0.999 {
        paint_edge_alpha(cr, frame.alpha, paint);
        return;
    }
    let left = stage.center_x - stage.bounds_w * 0.5;
    let top = stage.center_y - stage.bounds_h * 0.5;
    let width = (stage.bounds_w * factor).round().max(1.0) as i32;
    let height = (stage.bounds_h * factor).round().max(1.0) as i32;
    let Ok(surface) = ImageSurface::create(Format::ARgb32, width, height) else {
        paint_edge_alpha(cr, frame.alpha, paint);
        return;
    };
    let Ok(source) = Context::new(&surface) else {
        paint_edge_alpha(cr, frame.alpha, paint);
        return;
    };
    // The callback draws on the caller's context. Capture its output before
    // resampling so the sharp card never reaches the destination directly.
    cr.push_group();
    paint();
    let Ok(card) = cr.pop_group() else {
        return;
    };
    source.scale(
        f64::from(width) / stage.bounds_w.max(1e-6),
        f64::from(height) / stage.bounds_h.max(1e-6),
    );
    source.translate(-left, -top);
    source.set_source(&card).ok();
    source.paint().ok();
    surface.flush();
    let _ = cr.save();
    cr.rectangle(left, top, stage.bounds_w, stage.bounds_h);
    cr.clip();
    cr.translate(left, top);
    cr.scale(
        stage.bounds_w / f64::from(width),
        stage.bounds_h / f64::from(height),
    );
    cr.set_source_surface(&surface, 0.0, 0.0).ok();
    cr.source().set_filter(Filter::Good);
    cr.paint_with_alpha(frame.alpha).ok();
    let _ = cr.restore();
}
