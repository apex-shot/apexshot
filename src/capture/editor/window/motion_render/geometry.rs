/// The rectangle the Motion card is laid out inside: the background fill's
/// area. Exports lay out against the full frame; the editor lays out against
/// the bounded scene panel so padding can never push the card outside the
/// background. Both rectangles share the viewport's center.
#[derive(Clone, Copy)]
pub(crate) struct MotionStage {
    pub bounds_w: f64,
    pub bounds_h: f64,
    pub center_x: f64,
    pub center_y: f64,
    /// Output frames and the editor preview scale the composition up to fill
    /// them, so a small still is not left at its pixel size in the middle of
    /// an empty stage. Every other stage keeps the composition at most its
    /// native size, like Static's canvas.
    fills_stage: bool,
}

impl MotionStage {
    pub(crate) fn frame(width: f64, height: f64) -> Self {
        Self {
            bounds_w: width,
            bounds_h: height,
            center_x: width / 2.0,
            center_y: height / 2.0,
            fills_stage: false,
        }
    }

    /// The MP4 export and the Motion comparison frame: the composition fills
    /// the output resolution, so a small source keeps its padding proportions.
    pub(crate) fn output(width: f64, height: f64) -> Self {
        Self {
            fills_stage: true,
            ..Self::frame(width, height)
        }
    }

    /// A scene rectangle at an arbitrary origin: the static canvas is laid out
    /// inside a padded viewport, so its fill is not anchored at (0, 0).
    pub(crate) fn rect_at(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            bounds_w: width,
            bounds_h: height,
            center_x: x + width / 2.0,
            center_y: y + height / 2.0,
            fills_stage: false,
        }
    }

    /// The editor's scene panel for a composition canvas. The composition
    /// fills the panel, enlarging a small still past 1:1 the way the video
    /// editor's preview does.
    pub(super) fn preview(width: f64, height: f64, canvas_w: f64, canvas_h: f64) -> Self {
        let (_, _, bounds_w, bounds_h) =
            motion_preview_scene_rect(width, height, canvas_w, canvas_h);
        Self {
            bounds_w,
            bounds_h,
            center_x: width / 2.0,
            center_y: height / 2.0,
            fills_stage: true,
        }
    }

    fn composition_fit(&self, canvas_w: f64, canvas_h: f64) -> f64 {
        let fit = (self.bounds_w / canvas_w.max(1.0)).min(self.bounds_h / canvas_h.max(1.0));
        if self.fills_stage {
            fit
        } else {
            fit.min(1.0)
        }
    }
}

/// Largest centered rectangle with the requested aspect inside the given
/// bounds; `None` keeps the bounds unchanged.
pub(super) fn fit_stage_aspect(bounds_w: f64, bounds_h: f64, aspect: Option<f64>) -> (f64, f64) {
    let Some(aspect) = aspect else {
        return (bounds_w, bounds_h);
    };
    let width = bounds_w.min(bounds_h * aspect);
    (width, width / aspect)
}

/// The preview scene panel rectangle for a composition canvas, fitted to the
/// panel at any scale. Backdrop, foreground, controls and cache all use it.
pub(super) fn motion_preview_scene_rect(
    width: f64,
    height: f64,
    canvas_w: f64,
    canvas_h: f64,
) -> (f64, f64, f64, f64) {
    let (x, y, bounds_w, bounds_h) = motion_scene_bounds(width, height);
    let canvas_w = canvas_w.max(1.0);
    let canvas_h = canvas_h.max(1.0);
    let (fitted_w, _) = fit_stage_aspect(bounds_w, bounds_h, Some(canvas_w / canvas_h));
    let scale = fitted_w / canvas_w;
    let scene_w = canvas_w * scale;
    let scene_h = canvas_h * scale;
    (
        x + (bounds_w - scene_w) / 2.0,
        y + (bounds_h - scene_h) / 2.0,
        scene_w,
        scene_h,
    )
}

/// Original source dimensions behind a Motion card texture. The preview draws
/// a downscaled texture (`card_scale`) while exports draw it full size; every
/// card-space value has to be computed against the source, or the fixed-pixel
/// frame overhangs would shrink with the preview texture.
pub(super) fn motion_source_size(surface: &ImageSurface, card_scale: f64) -> (f64, f64) {
    let scale = if card_scale.is_finite() && card_scale > 0.0 {
        card_scale
    } else {
        1.0
    };
    (
        (f64::from(surface.width().max(1)) / scale).round().max(1.0),
        (f64::from(surface.height().max(1)) / scale)
            .round()
            .max(1.0),
    )
}

/// The composition canvas for a still: source dimensions, the shared
/// Appearance and the Frame ratio in one place, for the backdrop clip, the
/// card, the controls and the export size.
pub(in crate::capture::editor) fn motion_canvas(
    source_w: f64,
    source_h: f64,
    appearance: &MotionAppearance,
    frame: &MotionFrame,
) -> CompositionLayout {
    motion_background_composition(source_w, source_h, appearance, frame.effective_aspect())
        .compute()
}

#[derive(Clone, Copy)]
pub(crate) struct CardLayout {
    /// Static's shared card composition for the original source dimensions:
    /// the one description every Motion layer reads, so the normalized image
    /// rectangle cannot drift between the two editors.
    composition: CompositionLayout,
    stage: MotionStage,
    /// Stage pixels per composition-canvas pixel.
    canvas_fit: f64,
    /// Composition image center in stage pixels, before the camera transform.
    base_x: f64,
    base_y: f64,
    transform: MotionTransform,
    cx: f64,
    cy: f64,
}

/// Reference scale shared with the Static canvas: slider units are defined
/// against a 400px long edge, so a padding of 40 means 10% surround per side
/// no matter how large the screenshot is. Deliberately unclamped, exactly like
/// `BackgroundComposition`'s `scale_factor`: a clamp here would make Motion
/// (preview and export) render a different surround than Static for the same
/// stored value on very large or very small images.
pub(super) fn motion_reference_scale(img_w: f64, img_h: f64) -> f64 {
    img_w.max(img_h) / 400.0
}

/// Stage position of the composition's image center: the canvas is fitted and
/// centered in the stage exactly like Static centers its canvas in the
/// viewport, then the image's own inset and alignment place the card inside
/// it.
fn motion_composition_center(
    composition: &CompositionLayout,
    canvas_fit: f64,
    stage: MotionStage,
) -> (f64, f64) {
    let origin_x = stage.center_x - composition.canvas_width * canvas_fit / 2.0;
    let origin_y = stage.center_y - composition.canvas_height * canvas_fit / 2.0;
    (
        origin_x + (composition.image_rect.x + composition.image_rect.width / 2.0) * canvas_fit,
        origin_y + (composition.image_rect.y + composition.image_rect.height / 2.0) * canvas_fit,
    )
}

/// How far a still's frame and shadow reach past its card, in canvas pixels.
/// `source_width` is the width of the card texture the appearance is measured in.
pub(crate) fn static_card_reach(
    composition: &CompositionLayout,
    appearance: &MotionAppearance,
    source_width: u32,
) -> f64 {
    let rect = composition.image_rect;
    let long = rect.width.max(rect.height);
    let unit = long / 400.0;
    let spec = appearance.frame_style.spec();
    let mut frame = if spec.inset_border {
        0.0
    } else {
        appearance.border_thickness.max(0.0)
    };
    for outer in [spec.outer1, spec.outer2].into_iter().flatten() {
        frame += outer.gap + outer.thickness;
    }
    let sheets = [spec.backing1, spec.backing2]
        .into_iter()
        .flatten()
        .map(|sheet| {
            sheet.offset_x.abs().max(sheet.offset_y.abs()) * unit
                + sheet.rotation_deg.to_radians().sin().abs() * long / 2.0
        })
        .fold(0.0, f64::max);
    let frame = frame * unit + sheets;
    let shadow = if appearance.shadow_opacity > 0.0 {
        let (x, y) = appearance.shadow_position;
        // The blur's tail is too faint to need room past this.
        (appearance.shadow_blur * 0.8 + x.abs().max(y.abs())) * rect.width
            / f64::from(source_width.max(1))
    } else {
        0.0
    };
    let short = composition.canvas_width.min(composition.canvas_height);
    frame.max(shadow.min(short * 0.18))
}

/// Fit the base tilt at 100% zoom; the user's pan and zoom are applied afterward.
/// `reach` is what `static_card_reach` needs beyond the card itself.
pub(crate) fn fit_tilted_static_layout(
    mut composition: CompositionLayout,
    transform: MotionTransform,
    reach: f64,
) -> CompositionLayout {
    // The margin grows with the tilt from nothing, so a camera move that eases
    // out of or back to flat never snaps the card to another size.
    const FULL_MARGIN_TILT: f64 = 24.0;
    let tilt =
        transform.rotation_x.abs() + transform.rotation_y.abs() + transform.rotation_z.abs();
    if tilt <= 0.0 {
        return composition;
    }
    let ramp = (tilt / FULL_MARGIN_TILT).min(1.0);
    let w = composition.canvas_width;
    let h = composition.canvas_height;
    let base_tilt = MotionTransform {
        scale: 1.0,
        pos_x: 0.0,
        pos_y: 0.0,
        ..transform
    };
    let card = CardLayout::new(
        composition,
        MotionStage::rect_at(0.0, 0.0, w, h),
        base_tilt,
        (0.5, 0.5),
    );
    let (_, _, width, height) = card.view_bounds();
    let margin = (w.min(h) * 0.08).max(reach + w.min(h) * 0.02) * ramp;
    let fit = ((w - 2.0 * margin) / width.max(1e-6))
        .min((h - 2.0 * margin) / height.max(1e-6))
        .clamp(0.01, 1.0);
    let rect = &mut composition.image_rect;
    let (cx, cy) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    rect.width *= fit;
    rect.height *= fit;
    rect.x = cx - rect.width / 2.0;
    rect.y = cy - rect.height / 2.0;
    composition.draw_scale *= fit;
    composition
}

impl CardLayout {
    pub(crate) fn new(
        composition: CompositionLayout,
        stage: MotionStage,
        transform: MotionTransform,
        zoom_anchor: (f64, f64),
    ) -> Self {
        let canvas_fit = stage.composition_fit(composition.canvas_width, composition.canvas_height);
        let (base_x, base_y) = motion_composition_center(&composition, canvas_fit, stage);
        let mut layout = Self {
            composition,
            stage,
            canvas_fit,
            base_x,
            base_y,
            transform,
            cx: base_x,
            cy: base_y,
        };
        let (cx, cy) = layout.pose_center(transform, zoom_anchor);
        layout.cx = cx;
        layout.cy = cy;
        layout
    }

    /// The same composition under a different camera pose. Motion blur
    /// accumulates several poses of one card, and the zoom anchor depends on
    /// the pose, so each subframe re-centers the unchanged base layout.
    fn with_pose(&self, transform: MotionTransform, zoom_anchor: (f64, f64)) -> Self {
        let (cx, cy) = self.pose_center(transform, zoom_anchor);
        Self {
            transform,
            cx,
            cy,
            ..*self
        }
    }

    /// Camera framing in the background's coordinate space: pad top-right
    /// shows top-right, so the card moves opposite the camera and the pad
    /// edges map to the background edges at every scale.
    fn pose_center(&self, transform: MotionTransform, zoom_anchor: (f64, f64)) -> (f64, f64) {
        let cx = self.base_x - transform.pos_x * self.stage.bounds_w * 0.5;
        let cy = self.base_y - transform.pos_y * self.stage.bounds_h * 0.5;
        let (anchor_x, anchor_y) = zoom_anchor;
        if (transform.scale - 1.0).abs() < f64::EPSILON
            || ((anchor_x - 0.5).abs() < f64::EPSILON && (anchor_y - 0.5).abs() < f64::EPSILON)
        {
            return (cx, cy);
        }
        let half_w = self.img_w() * self.source_fit() / 2.0;
        let half_h = self.img_h() * self.source_fit() / 2.0;
        let local_x = (anchor_x * 2.0 - 1.0) * half_w;
        let local_y = (anchor_y * 2.0 - 1.0) * half_h;
        let mut unzoomed = transform;
        unzoomed.scale = 1.0;
        let before = project_point(
            local_x,
            local_y,
            unzoomed,
            card_depth(half_w, half_h, transform.perspective),
        );
        let scaled_half_w = half_w * transform.scale;
        let scaled_half_h = half_h * transform.scale;
        let after = project_point(
            local_x * transform.scale,
            local_y * transform.scale,
            transform,
            card_depth(scaled_half_w, scaled_half_h, transform.perspective),
        );
        (cx + before.0 - after.0, cy + before.1 - after.1)
    }

    /// Original source width of the card.
    pub(crate) fn img_w(&self) -> f64 {
        self.composition.image_rect.width / self.composition.draw_scale
    }

    /// Original source height of the card.
    fn img_h(&self) -> f64 {
        self.composition.image_rect.height / self.composition.draw_scale
    }

    /// Stage pixels per source pixel, including the composition's draw scale.
    pub(crate) fn source_fit(&self) -> f64 {
        self.composition.draw_scale * self.canvas_fit
    }

    pub(crate) fn project(&self, image_x: f64, image_y: f64) -> (f64, f64) {
        let hw = self.composition.image_rect.width * self.canvas_fit * self.transform.scale / 2.0;
        let hh = self.composition.image_rect.height * self.canvas_fit * self.transform.scale / 2.0;
        let depth = card_depth(hw, hh, self.transform.perspective);
        let (x, y) = project_point(
            (image_x / self.img_w() * 2.0 - 1.0) * hw,
            (image_y / self.img_h() * 2.0 - 1.0) * hh,
            self.transform,
            depth,
        );
        (self.cx + x, self.cy + y)
    }

    /// Widget-space bounding box of the posed card, as `(x, y, width,
    /// height)`. Perspective warps the quad, so the box is taken from the four
    /// projected corners rather than the untransformed card.
    pub(crate) fn view_bounds(&self) -> (f64, f64, f64, f64) {
        let corners = [
            self.project(0.0, 0.0),
            self.project(self.img_w(), 0.0),
            self.project(self.img_w(), self.img_h()),
            self.project(0.0, self.img_h()),
        ];
        let min_x = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let min_y = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let max_x = corners
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let max_y = corners
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max);
        (min_x, min_y, max_x - min_x, max_y - min_y)
    }

    fn local_matrix(&self, image_x: f64, image_y: f64) -> Option<Matrix> {
        let origin = self.project(image_x, image_y);
        let x = self.project(image_x + 1.0, image_y);
        let y = self.project(image_x, image_y + 1.0);
        let xx = x.0 - origin.0;
        let yx = x.1 - origin.1;
        let xy = y.0 - origin.0;
        let yy = y.1 - origin.1;
        if (xx * yy - xy * yx).abs() < 1e-8 {
            return None;
        }
        Some(Matrix::new(
            xx,
            yx,
            xy,
            yy,
            origin.0 - xx * image_x - xy * image_y,
            origin.1 - yx * image_x - yy * image_y,
        ))
    }

    pub(crate) fn unproject(&self, view_x: f64, view_y: f64) -> (f64, f64) {
        // Undo roll, then solve for the two card coordinates divided by
        // the perspective denominator. Depth is linear in those coordinates,
        // so we can recover the denominator without a grid search per event.
        let (sz, cz) = self.transform.rotation_z.to_radians().sin_cos();
        let (sx, cx) = self.transform.rotation_x.to_radians().sin_cos();
        let (sy, cy) = self.transform.rotation_y.to_radians().sin_cos();
        let hw = self.img_w() * self.source_fit() * self.transform.scale * 0.5;
        let hh = self.img_h() * self.source_fit() * self.transform.scale * 0.5;
        if (cx * cy).abs() < 1e-9 || hw <= 0.0 || hh <= 0.0 {
            return (0.5, 0.5);
        }
        let dx = view_x - self.cx;
        let dy = view_y - self.cy;
        let x = (cz * dx + sz * dy) / cy;
        let y = (cz * dy - sz * dx - sx * sy * x) / cx;
        let z = sx * y - cx * sy * x;
        let depth = card_depth(hw, hh, self.transform.perspective).max(1.0);
        // Match project_point's near-plane guard, including off-card drags.
        let w = (1.0 - z / depth).clamp(1.0 / 2.5, 1.0 / 0.35);
        (
            (0.5 + x / (2.0 * hw * w)).clamp(0.0, 1.0),
            (0.5 + y / (2.0 * hh * w)).clamp(0.0, 1.0),
        )
    }
}

/// Maximum travel of any card corner between two poses, in stage pixels.
/// The motion blur renderer sizes its temporal sample count from this so the
/// smear gradient stays continuous even during fast camera moves.
pub(super) fn card_corner_travel(
    base: CardLayout,
    from: MotionTransform,
    from_anchor: (f64, f64),
    to: MotionTransform,
    to_anchor: (f64, f64),
) -> f64 {
    let corners = |transform: MotionTransform, anchor: (f64, f64)| {
        let layout = base.with_pose(transform, anchor);
        [
            layout.project(0.0, 0.0),
            layout.project(layout.img_w(), 0.0),
            layout.project(layout.img_w(), layout.img_h()),
            layout.project(0.0, layout.img_h()),
        ]
    };
    let from = corners(from, from_anchor);
    let to = corners(to, to_anchor);
    from.iter()
        .zip(to.iter())
        .map(|(a, b)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt())
        .fold(0.0, f64::max)
}

/// Card layout for the interactive Motion preview: the widget's allocated
/// size and the still's full-resolution surface, laid out in the same
/// composition the renderer draws. Pointer placement and title hit testing
/// share it, so a click lands where the title is drawn.
pub(crate) fn motion_preview_card_layout(
    card: &ImageSurface,
    width: f64,
    height: f64,
    motion: &MotionState,
    time: f64,
) -> CardLayout {
    let (source_w, source_h) = motion_source_size(card, 1.0);
    let composition = motion_canvas(source_w, source_h, &motion.appearance, &motion.frame);
    let stage = MotionStage::preview(
        width,
        height,
        composition.canvas_width,
        composition.canvas_height,
    );
    CardLayout::new(
        composition,
        stage,
        motion.sample(time),
        motion.zoom_anchor_at(time),
    )
}

/// Convert a pointer in the Motion preview back into the source artboard.
/// Invert the same perspective projection used by the card mesh.
#[cfg(test)]
pub fn view_point_to_motion_text_position(
    layout: CardLayout,
    view_x: f64,
    view_y: f64,
) -> (f64, f64) {
    let best = layout.unproject(view_x, view_y);
    (best.0.clamp(0.05, 0.95), best.1.clamp(0.05, 0.95))
}

/// Preview-only scene panel: an inset rectangle that keeps the editor's
/// checkerboard visible around the Motion fill as its boundary.
pub(super) const PREVIEW_INSET: i32 = 24;

fn motion_scene_bounds(width: f64, height: f64) -> (f64, f64, f64, f64) {
    let margin = f64::from(PREVIEW_INSET);
    let w = width.max(0.0);
    let h = height.max(0.0);
    let inset = margin.min(w.min(h) * 0.25);
    (
        inset,
        inset,
        (w - inset * 2.0).max(1.0),
        (h - inset * 2.0).max(1.0),
    )
}

fn rounded_rectangle(context: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    // Motion card shares the static smooth-corner outline so preview, export
    // and thumbnails agree; see render::rounded_rect_path.
    crate::capture::editor::render::rounded_rect_path(context, x, y, width, height, radius);
}

/// Stage-space outline of a card-space rounded rect under the live camera.
///
/// Borders, the Liquid rim and inset bands must hug the card edge even
/// mid-clip. Tracing the projected quad instead draws a sharp frame around
/// a rounded image while the clip plays — the image keeps its radius via
/// texture alpha, so the frame visibly loses it and snaps back when
/// playback stops. Sampling the same superellipse corners as
/// `render::rounded_rect_path` and pushing them through the perspective
/// projection keeps every pose consistent. Straight edges need no samples
/// (projective transforms preserve lines); `radius` uses the same
/// card-space units as the mesh grid (`hw`/`hh` include fit and scale).
fn projected_rounded_rect_points(
    half_w: f64,
    half_h: f64,
    radius: f64,
    transform: MotionTransform,
    depth: f64,
    cx: f64,
    cy: f64,
) -> Vec<(f64, f64)> {
    const SEGMENTS_PER_CORNER: usize = 10;
    let half_w = half_w.max(0.0);
    let half_h = half_h.max(0.0);
    let radius = radius.clamp(0.0, half_w.min(half_h));
    let project = |x: f64, y: f64| {
        let (px, py) = project_point(x, y, transform, depth);
        (cx + px, cy + py)
    };
    if radius <= 0.001 {
        // Sharp-mitered frame, matching the zero-radius flat path.
        return [
            (half_w, -half_h),
            (half_w, half_h),
            (-half_w, half_h),
            (-half_w, -half_h),
        ]
        .into_iter()
        .map(|(x, y)| project(x, y))
        .collect();
    }
    // (center_x, center_y, start_angle) in path order: TR, BR, BL, TL.
    let corners = [
        (
            half_w - radius,
            -half_h + radius,
            -std::f64::consts::FRAC_PI_2,
        ),
        (half_w - radius, half_h - radius, 0.0),
        (
            -half_w + radius,
            half_h - radius,
            std::f64::consts::FRAC_PI_2,
        ),
        (-half_w + radius, -half_h + radius, std::f64::consts::PI),
    ];
    let mut out = Vec::with_capacity(4 * (SEGMENTS_PER_CORNER + 1));
    for (center_x, center_y, start) in corners {
        for step in 0..=SEGMENTS_PER_CORNER {
            let angle =
                start + (step as f64) / (SEGMENTS_PER_CORNER as f64) * std::f64::consts::FRAC_PI_2;
            let (sine, cosine) = angle.sin_cos();
            out.push(project(
                center_x + radius * cosine.signum() * cosine.abs().sqrt(),
                center_y + radius * sine.signum() * sine.abs().sqrt(),
            ));
        }
    }
    out
}

/// Cairo path through projected outline points.
fn path_through_points(context: &Context, points: &[(f64, f64)]) {
    let mut first = true;
    for (x, y) in points {
        if first {
            context.move_to(*x, *y);
            first = false;
        } else {
            context.line_to(*x, *y);
        }
    }
    context.close_path();
}
