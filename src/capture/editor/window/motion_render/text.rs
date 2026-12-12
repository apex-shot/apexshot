use unicode_segmentation::UnicodeSegmentation;

/// A title's font size in its reference rectangle: card titles keep the
/// recovered 6 %-of-card-height rule and its pixel cap, measured in source
/// pixels so preview and export round the same clamp.
fn motion_text_card_font_px(source_h: f64, size: f64) -> f64 {
    (source_h * 0.06 * size.clamp(MIN_MOTION_TEXT_SIZE, MAX_MOTION_TEXT_SIZE)).clamp(14.0, 160.0)
}

/// The rectangle a title is measured against. Card titles compose through the
/// card's own matrix; Canvas titles sit on the composition with no image
/// transform at all.
struct MotionTextReference {
    matrix: Matrix,
    card: Option<CardLayout>,
    width: f64,
    height: f64,
    font_size: f64,
}

fn motion_text_reference(
    layout: CardLayout,
    segment: &MotionTextSegment,
) -> Option<MotionTextReference> {
    let stage = layout.stage;
    if segment.annotation_coordinate_space.is_canvas() {
        return Some(MotionTextReference {
            matrix: Matrix::new(
                1.0,
                0.0,
                0.0,
                1.0,
                stage.center_x - stage.bounds_w * 0.5,
                stage.center_y - stage.bounds_h * 0.5,
            ),
            card: None,
            width: stage.bounds_w,
            height: stage.bounds_h,
            font_size: 0.06 * stage.bounds_h * segment.size.max(0.01),
        });
    }
    let font_size = motion_text_card_font_px(layout.img_h(), segment.size);
    Some(MotionTextReference {
        matrix: Matrix::identity(),
        card: Some(layout),
        width: layout.img_w(),
        height: layout.img_h(),
        font_size,
    })
}

/// Compose affine maps by pushing the inner map's basis through the outer one.
/// Reading three points leaves no doubt about multiplication order: the result
/// maps a point through `inner` and then through `outer`.
fn motion_text_compose(outer: &Matrix, inner: &Matrix) -> Matrix {
    let (p0, p1, p2) = (
        inner.transform_point(0.0, 0.0),
        inner.transform_point(1.0, 0.0),
        inner.transform_point(0.0, 1.0),
    );
    let (q0, q1, q2) = (
        outer.transform_point(p0.0, p0.1),
        outer.transform_point(p1.0, p1.1),
        outer.transform_point(p2.0, p2.1),
    );
    Matrix::new(
        q1.0 - q0.0,
        q1.1 - q0.1,
        q2.0 - q0.0,
        q2.1 - q0.1,
        q0.0,
        q0.1,
    )
}

/// Affine that lands a paragraph box's top-left origin on the stage with the
/// box centre at `(center_x, center_y)` and the box rotated about that centre.
fn motion_text_box_matrix(
    center_x: f64,
    center_y: f64,
    box_w: f64,
    box_h: f64,
    rotation: f64,
    scale: f64,
) -> Matrix {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (sin, cos) = (sin * scale, cos * scale);
    let (half_w, half_h) = (box_w * 0.5, box_h * 0.5);
    Matrix::new(
        cos,
        sin,
        -sin,
        cos,
        center_x - (cos * half_w - sin * half_h),
        center_y - (sin * half_w + cos * half_h),
    )
}

/// One revealed rectangle of the paragraph, in paragraph-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MotionTextRevealRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Which part of the paragraph the entrance has revealed. Completed rows stay
/// whole and only the row being typed is cut, so an earlier finished line can
/// never lose its tail to a later short one. The revealed ranges come from the
/// layout's own visual ranges, so right-to-left and mixed runs reveal in their
/// reading order instead of left to right.
#[derive(Debug, Clone, PartialEq)]
enum MotionTextReveal {
    All,
    Nothing,
    Rects(Vec<MotionTextRevealRect>),
}

impl MotionTextReveal {
    fn contains(&self, x: f64, y: f64) -> bool {
        match self {
            Self::All => true,
            Self::Nothing => false,
            Self::Rects(rects) => rects.iter().any(|rect| {
                x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
            }),
        }
    }

    fn clip(&self, context: &Context) {
        let Self::Rects(rects) = self else {
            return;
        };
        for rect in rects {
            context.rectangle(rect.x, rect.y, rect.width, rect.height);
        }
        context.clip();
    }
}

/// A shaped paragraph plus where it lands. Drawing and hit-testing both use
/// this, so rotation, paragraph box, attachment and entrance offset can never
/// disagree between what is painted and what the pointer can grab.
pub(in crate::capture::editor::window) struct MotionTextPlacement {
    layout: pango::Layout,
    style: MotionTextStyle,
    format: MotionTextFormat,
    font_size: f64,
    to_stage: Matrix,
    reveal: MotionTextReveal,
    reference: MotionTextReference,
    position_range: [(f64, f64); 2],
    position_band: (f64, f64),
    anchor: (f64, f64),
}

impl MotionTextPlacement {
    fn effective_alpha(&self) -> f64 {
        self.style.alpha * self.format.color[3]
    }

    fn to_local(&self, stage_x: f64, stage_y: f64) -> Option<(f64, f64)> {
        let inverse = self.to_stage.try_invert().ok()?;
        Some(inverse.transform_point(stage_x, stage_y))
    }

    fn ink_local(&self) -> (f64, f64, f64, f64) {
        let (ink, _) = self.layout.pixel_extents();
        (
            f64::from(ink.x()),
            f64::from(ink.y()),
            f64::from(ink.width()),
            f64::from(ink.height()),
        )
    }

    /// Stage-space hit test: inside the revealed part of the paragraph and on
    /// the visible glyphs, with a small slop so a thin line stays grabbable.
    pub(in crate::capture::editor::window) fn contains_stage_point(
        &self,
        stage_x: f64,
        stage_y: f64,
        slop: f64,
    ) -> bool {
        if self.effective_alpha() < 0.02 {
            return false;
        }
        let Some((x, y)) = self.to_local(stage_x, stage_y) else {
            return false;
        };
        if !self.reveal.contains(x, y) {
            return false;
        }
        if let Some(card) = self.reference.card {
            let points = [
                card.project(0.0, 0.0),
                card.project(card.img_w(), 0.0),
                card.project(card.img_w(), card.img_h()),
                card.project(0.0, card.img_h()),
            ];
            let mut crosses = (0..4).map(|index| {
                let a = points[index];
                let b = points[(index + 1) % 4];
                (b.0 - a.0) * (stage_y - a.1) - (b.1 - a.1) * (stage_x - a.0)
            });
            if !crosses.clone().all(|cross| cross >= -1e-6) && !crosses.all(|cross| cross <= 1e-6) {
                return false;
            }
        }
        let (ink_x, ink_y, ink_w, ink_h) = self.ink_local();
        x >= ink_x - slop
            && x <= ink_x + ink_w + slop
            && y >= ink_y - slop
            && y <= ink_y + ink_h + slop
    }

    /// Slop in paragraph-local units for a pointer tolerance given in stage
    /// pixels, capped so it can never reach past the text itself.
    pub(in crate::capture::editor::window) fn local_slop(&self, stage_px: f64) -> f64 {
        let (x, y) = self.to_stage.transform_distance(1.0, 0.0);
        (stage_px / x.hypot(y).max(1e-6)).min(self.font_size * 0.35)
    }

    pub(in crate::capture::editor::window) fn anchor_view_point(&self) -> (f64, f64) {
        if let Some(card) = self.reference.card {
            card.project(self.anchor.0, self.anchor.1)
        } else {
            self.reference
                .matrix
                .transform_point(self.anchor.0, self.anchor.1)
        }
    }

    pub(in crate::capture::editor::window) fn position_at(
        &self,
        view_x: f64,
        view_y: f64,
    ) -> Option<(f64, f64)> {
        let point = if let Some(card) = self.reference.card {
            let (x, y) = card.unproject(view_x, view_y);
            (x * self.reference.width, y * self.reference.height)
        } else {
            self.reference
                .matrix
                .try_invert()
                .ok()?
                .transform_point(view_x, view_y)
        };
        let (min, max) = self.position_band;
        let position = |value: f64, extent: f64, (low, high): (f64, f64)| {
            if high - low < 1e-6 {
                return (min + max) * 0.5;
            }
            if value <= low + 1e-6 {
                return min;
            }
            if value >= high - 1e-6 {
                return max;
            }
            (value / extent).clamp(min, max)
        };
        Some((
            position(point.0, self.reference.width, self.position_range[0]),
            position(point.1, self.reference.height, self.position_range[1]),
        ))
    }
}

fn motion_text_layout(
    context: &Context,
    format: &MotionTextFormat,
    text: &str,
    font_size: f64,
    wrap_width: f64,
) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(context);
    let mut description = pango::FontDescription::new();
    description.set_family(&format.font_family);
    description.set_absolute_size(font_size * f64::from(pango::SCALE));
    description.set_weight(if format.bold {
        pango::Weight::Bold
    } else {
        pango::Weight::Normal
    });
    description.set_style(if format.italic {
        pango::Style::Italic
    } else {
        pango::Style::Normal
    });
    layout.set_font_description(Some(&description));
    layout.set_text(text);
    layout.set_line_spacing(
        format
            .line_spacing
            .clamp(MIN_MOTION_TEXT_LINE_SPACING, MAX_MOTION_TEXT_LINE_SPACING) as f32,
    );
    if format.letter_spacing.abs() > 1e-6 {
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrInt::new_letter_spacing(
            (format.letter_spacing * font_size * f64::from(pango::SCALE)).round() as i32,
        ));
        layout.set_attributes(Some(&attributes));
    }
    layout.set_alignment(match format.alignment {
        MotionTextAlignment::Left => pango::Alignment::Left,
        MotionTextAlignment::Center => pango::Alignment::Center,
        MotionTextAlignment::Right => pango::Alignment::Right,
    });
    if wrap_width > 0.0 {
        layout.set_width((wrap_width * f64::from(pango::SCALE)).round() as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
    } else if layout.line_count() > 1 {
        let (_, logical) = layout.pixel_extents();
        layout.set_width(logical.width() * pango::SCALE);
    }
    layout
}

/// The text the title actually draws. An untitled clip still shows its
/// placeholder, exactly as the single-line painter did.
fn motion_text_content(segment: &MotionTextSegment) -> &str {
    if segment.text.trim().is_empty() {
        "Title"
    } else {
        segment.text.as_str()
    }
}

/// Byte offset the entrance has revealed, or `None` when nothing shows yet.
fn motion_text_revealed_bytes(text: &str, scope: MotionTextScope, reveal: f64) -> Option<usize> {
    if reveal >= 0.999 {
        return Some(text.len());
    }
    if reveal <= 0.0 {
        return None;
    }
    match scope {
        MotionTextScope::Character => {
            let boundaries = text
                .grapheme_indices(true)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let count = (boundaries.len() as f64 * reveal).ceil() as usize;
            Some(boundaries.get(count).copied().unwrap_or(text.len()))
        }
        MotionTextScope::Word => {
            let words = text.unicode_word_indices().collect::<Vec<_>>();
            if words.is_empty() {
                return Some(text.len());
            }
            let count = (words.len() as f64 * reveal).ceil() as usize;
            Some(
                words
                    .get(count.saturating_sub(1))
                    .map(|(index, word)| index + word.len())
                    .unwrap_or(text.len()),
            )
        }
        MotionTextScope::Block => Some(text.len()),
        MotionTextScope::Line => {
            let lines = text.split('\n').count();
            let count = (lines as f64 * reveal).ceil() as usize;
            if count >= lines {
                return Some(text.len());
            }
            let mut offset = 0usize;
            for (index, line) in text.split('\n').enumerate() {
                if index == count {
                    return Some(offset);
                }
                offset += line.len() + 1;
            }
            Some(text.len())
        }
    }
}

fn motion_text_reveal(
    layout: &pango::Layout,
    text: &str,
    scope: MotionTextScope,
    reveal: f64,
    box_w: f64,
    bleed: f64,
) -> MotionTextReveal {
    let Some(bytes) = motion_text_revealed_bytes(text, scope, reveal) else {
        return MotionTextReveal::Nothing;
    };
    if bytes >= text.len() {
        return MotionTextReveal::All;
    }
    let unit = f64::from(pango::SCALE);
    let mut rects = Vec::new();
    for line_index in 0..layout.line_count() {
        let Some(line) = layout.line(line_index) else {
            continue;
        };
        let start = line.start_index();
        if start < 0 || start as usize >= bytes {
            break;
        }
        let row = layout.index_to_pos(start);
        let top = f64::from(row.y()) / unit;
        let height = f64::from(row.height()) / unit;
        if (start as usize) + (line.length().max(0) as usize) <= bytes {
            rects.push(MotionTextRevealRect {
                x: -bleed,
                y: top,
                width: box_w + bleed * 2.0,
                height,
            });
            continue;
        }
        for pair in line.x_ranges(start, bytes as i32).chunks_exact(2) {
            let (from, to) = (f64::from(pair[0]) / unit, f64::from(pair[1]) / unit);
            rects.push(MotionTextRevealRect {
                x: from.min(to),
                y: top,
                width: (to - from).abs(),
                height,
            });
        }
    }
    if rects.is_empty() {
        return MotionTextReveal::Nothing;
    }
    MotionTextReveal::Rects(rects)
}

pub(in crate::capture::editor::window) fn motion_text_placement(
    context: &Context,
    card_layout: CardLayout,
    segment: &MotionTextSegment,
    time: f64,
) -> Option<MotionTextPlacement> {
    let style = segment.sample(time)?;
    let mut reference = motion_text_reference(card_layout, segment)?;
    let format = &segment.format;
    let text = motion_text_content(segment);
    let wrap_width = if format.wrap_width > 0.0 {
        format.wrap_width.clamp(MIN_MOTION_TEXT_WIDTH, 1.0) * reference.width
    } else {
        0.0
    };
    let layout = motion_text_layout(context, format, text, reference.font_size, wrap_width);
    let (ink, logical) = layout.pixel_extents();
    let box_w = if wrap_width > 0.0 {
        wrap_width
    } else {
        f64::from(logical.width())
    };
    let box_h = f64::from(logical.height());
    let outline = format.outline_width * reference.font_size * 0.5;
    let shadow = if format.shadow {
        reference.font_size * 0.06
    } else {
        0.0
    };
    let left = f64::from(ink.x()) - outline;
    let top = f64::from(ink.y()) - outline;
    let right = f64::from(ink.x() + ink.width()) + outline;
    let bottom = f64::from(ink.y() + ink.height()) + outline + shadow;
    let rotation = motion_text_box_matrix(0.0, 0.0, box_w, box_h, format.rotation, 1.0);
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)]
        .map(|(x, y)| rotation.transform_point(x, y));
    let min_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let max_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let max_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let inset = reference.font_size * 0.03;
    let scale = ((reference.width - inset * 2.0).max(1.0) / (max_x - min_x).max(1.0))
        .min((reference.height - inset * 2.0).max(1.0) / (max_y - min_y).max(1.0))
        .min(1.0);
    let half_w = (max_x - min_x) * scale * 0.5;
    let half_h = (max_y - min_y) * scale * 0.5;
    let position_range = [
        (half_w + inset, reference.width - half_w - inset),
        (half_h + inset, reference.height - half_h - inset),
    ];
    let position_band = if segment.annotation_coordinate_space.is_canvas() {
        (0.0, 1.0)
    } else {
        (MIN_MOTION_TEXT_POS, MAX_MOTION_TEXT_POS)
    };
    let position = |value: f64, extent: f64, (low, high): (f64, f64)| {
        (value.clamp(position_band.0, position_band.1) * extent).clamp(low, high.max(low))
    };
    let anchor = (
        position(segment.pos_x, reference.width, position_range[0]),
        position(segment.pos_y, reference.height, position_range[1]),
    );
    if let Some(card) = reference.card {
        reference.matrix = card.local_matrix(anchor.0, anchor.1)?;
    }
    let center_x =
        anchor.0 - (min_x + max_x) * scale * 0.5 + style.offset_x * reference.height / 1080.0;
    let center_y =
        anchor.1 - (min_y + max_y) * scale * 0.5 + style.offset_y * reference.height / 1080.0;
    let to_stage = motion_text_compose(
        &reference.matrix,
        &motion_text_box_matrix(center_x, center_y, box_w, box_h, format.rotation, scale),
    );
    let reveal = motion_text_reveal(
        &layout,
        text,
        segment.scope,
        style.reveal,
        box_w,
        reference.font_size,
    );
    Some(MotionTextPlacement {
        layout,
        style,
        format: format.clone(),
        font_size: reference.font_size,
        to_stage,
        reveal,
        reference,
        position_range,
        position_band,
        anchor,
    })
}

impl MotionTextPlacement {
    fn paint(&self, context: &Context) {
        let format_color = self.format.color;
        let alpha = self.effective_alpha();
        if alpha < 0.02 || self.reveal == MotionTextReveal::Nothing {
            return;
        }
        let _ = context.save();
        if let Some(card) = self.reference.card {
            let points = [
                card.project(0.0, 0.0),
                card.project(card.img_w(), 0.0),
                card.project(card.img_w(), card.img_h()),
                card.project(0.0, card.img_h()),
            ];
            path_through_points(context, &points);
            context.clip();
        }
        // Cairo keeps the current path across save/restore. Pango otherwise
        // starts at the last point left by an overlay (such as the Studio mark).
        context.new_path();
        context.transform(self.to_stage);
        self.reveal.clip(context);
        context.set_line_join(gtk4::cairo::LineJoin::Round);
        context.set_line_cap(gtk4::cairo::LineCap::Round);
        let outline = self.format.outline_width * self.font_size;
        context.set_line_width(outline.max(0.0));
        if self.format.shadow {
            let _ = context.save();
            context.translate(0.0, self.font_size * 0.06);
            context.set_source_rgba(0.0, 0.0, 0.0, alpha * 0.42);
            pangocairo::functions::layout_path(context, &self.layout);
            if outline > 0.0 {
                let _ = context.stroke_preserve();
            }
            let _ = context.fill();
            let _ = context.restore();
        }
        context.set_source_rgba(format_color[0], format_color[1], format_color[2], alpha);
        pangocairo::functions::layout_path(context, &self.layout);
        if outline > 0.0 {
            let _ = context.stroke_preserve();
        }
        let _ = context.fill();
        let _ = context.restore();
    }
}

/// Draw every title. Card-attached titles follow the camera; Canvas titles are
/// a layer of their own and never inherit the image transform.
/// Text occupies a column outside the image. Only the card's center moves;
/// its composition scale stays identical to the frame without text.
struct OutsideTextLayout {
    card_stage: MotionStage,
    text_width: f64,
    heights: Vec<f64>,
    font_size: f64,
    x: f64,
    y: f64,
    alpha: f64,
}

fn outside_text_layout_at(
    context: &Context,
    stage: MotionStage,
    motion: &MotionState,
    time: f64,
    composition: CompositionLayout,
) -> Option<OutsideTextLayout> {
    let texts: Vec<_> = motion
        .text_segments
        .iter()
        .filter(|s| !s.is_disabled && !s.text.trim().is_empty() && time >= s.start && time <= s.end)
        .collect();
    let first = texts.first()?;
    let anchor = first.format.outside_anchor.min(3);
    let side = anchor == 0 || anchor == 2;
    let margin = stage.bounds_w.min(stage.bounds_h) * 0.06;
    let font_size = stage.bounds_h * 0.06;
    let gap = font_size * first.format.outside_gap.clamp(0.0, 300.0) / 100.0;
    let fraction = if first.format.wrap_width > 0.0 {
        first.format.wrap_width
    } else if side {
        0.35
    } else {
        0.8
    };
    let fraction = if side { fraction.clamp(0.2, 0.6) } else { 0.85 };
    let text_width = (stage.bounds_w * fraction).min(stage.bounds_w - margin * 2.0);
    let mut ink_left = f64::INFINITY;
    let mut ink_right = f64::NEG_INFINITY;
    let mut heights: Vec<_> = texts
        .iter()
        .map(|s| {
            let layout = motion_text_layout(
                context,
                &s.format,
                motion_text_content(s),
                font_size * s.size,
                text_width,
            );
            let (ink, _) = layout.pixel_extents();
            ink_left = ink_left.min(f64::from(ink.x()));
            ink_right = ink_right.max(f64::from(ink.x() + ink.width()));
            f64::from(layout.pixel_size().1).max(1.0) + font_size * 0.12
        })
        .collect();
    let total: f64 = heights.iter().sum();
    let scale = ((stage.bounds_h - margin * 2.0) / total.max(1.0)).min(1.0);
    for height in &mut heights {
        *height *= scale;
    }
    let total: f64 = heights.iter().sum();
    let left = stage.center_x - stage.bounds_w * 0.5;
    let top = stage.center_y - stage.bounds_h * 0.5;
    let base = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
    let (image_left, image_top) = base.project(0.0, 0.0);
    let (image_right, image_bottom) = base.project(base.img_w(), base.img_h());
    let align = f64::from(first.format.outside_alignment.min(2)) / 2.0;
    // Align the visible group, including short titles in a wide paragraph.
    let row_x = left + margin - ink_left
        + (stage.bounds_w - 2.0 * margin - (ink_right - ink_left)).max(0.0) * align;
    let target = |anchor| match anchor {
        0 => (
            left + margin,
            top + margin + (stage.bounds_h - margin * 2.0 - total) * align,
            left + margin + text_width + gap - image_left,
            0.0,
        ),
        1 => (
            row_x,
            top + margin,
            0.0,
            top + margin + total + gap - image_top,
        ),
        2 => (
            left + stage.bounds_w - margin - text_width,
            top + margin + (stage.bounds_h - margin * 2.0 - total) * align,
            left + stage.bounds_w - margin - text_width - gap - image_right,
            0.0,
        ),
        _ => (
            row_x,
            top + stage.bounds_h - margin - total,
            0.0,
            top + stage.bounds_h - margin - total - gap - image_bottom,
        ),
    };
    let (x, y, dx, dy) = target(anchor);
    let start = texts.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
    let end = texts.iter().map(|s| s.end).fold(0.0, f64::max);
    let ease = |v: f64| {
        let v = v.clamp(0.0, 1.0);
        v * v * (3.0 - 2.0 * v)
    };
    let travel = ((end - start) * 0.35).clamp(0.001, 0.5);
    let amount = ease((time - start) / travel).min(ease((end - time) / travel));
    let mut result = OutsideTextLayout {
        card_stage: MotionStage {
            center_x: stage.center_x + dx * amount,
            center_y: stage.center_y + dy * amount,
            ..stage
        },
        text_width,
        heights,
        font_size: font_size * scale,
        // Travel with the image edge so the title never fades in over it.
        x: x + dx * (amount - 1.0),
        y: y + dy * (amount - 1.0),
        alpha: amount,
    };
    if let Some(from) = first.format.outside_from_anchor {
        let mut previous = motion.clone();
        for text in &mut previous.text_segments {
            text.format.outside_anchor = from;
            if let Some(alignment) = first.format.outside_from_alignment {
                text.format.outside_alignment = alignment;
            }
            text.format.outside_from_anchor = None;
        }
        if let Some(old) = outside_text_layout_at(context, stage, &previous, time, composition) {
            let mix = first.format.outside_mix.clamp(0.0, 1.0);
            let lerp = |a: f64, b: f64| a + (b - a) * mix;
            let (start_x, start_y) = match first.format.outside_card_start {
                Some((x, y)) => (
                    stage.center_x + x * stage.bounds_w,
                    stage.center_y + y * stage.bounds_h,
                ),
                None => (old.card_stage.center_x, old.card_stage.center_y),
            };
            result.card_stage.center_x = lerp(start_x, result.card_stage.center_x);
            result.card_stage.center_y = lerp(start_y, result.card_stage.center_y);
            let (dx, dy) = first.format.outside_drag_offset;
            result.x = lerp(old.x + dx * stage.bounds_w, result.x);
            result.y = lerp(old.y + dy * stage.bounds_h, result.y);
            result.text_width = lerp(old.text_width, result.text_width);
            result.font_size = lerp(old.font_size, result.font_size);
            for (height, old_height) in result.heights.iter_mut().zip(old.heights) {
                *height = lerp(old_height, *height);
            }
        }
    }
    Some(result)
}

fn outside_line(
    context: &Context,
    card: CardLayout,
    segment: &MotionTextSegment,
    time: f64,
    group: &OutsideTextLayout,
    y: f64,
    height: f64,
) -> Option<(MotionTextPlacement, Option<TextEffectFrame>)> {
    let mut text = segment.clone();
    text.annotation_coordinate_space =
        crate::recording::editor::model::MotionTextCoordinateSpace::Canvas;
    text.pos_x = 0.5;
    text.pos_y = 0.5;
    text.size = group.font_size * segment.size / (0.06 * height).max(1e-6);
    text.format.wrap_width = 1.0;
    text.format.color[3] *= group.alpha;
    let mut reference = card;
    reference.stage = MotionStage::rect_at(group.x, y, group.text_width, height);
    let frame = TextEffectFrame::at(&text, time);
    // The group painter applies all transforms, including the reveal.
    if frame.is_some() {
        text.animation = Effect::None;
        text.format.emphasis_animation = Effect::None;
        text.format.exit_animation = Effect::None;
    }
    let mut placement = motion_text_placement(context, reference, &text, time)?;
    let (ink, _) = placement.layout.pixel_extents();
    let ink_center = f64::from(ink.x()) + f64::from(ink.width()) * 0.5;
    placement
        .to_stage
        .translate(ink_center - group.text_width * 0.5, 0.0);
    Some((placement, frame))
}

pub(super) fn hovered_text(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    pointer: (f64, f64),
) -> Option<(usize, [f64; 4])> {
    let group = outside_text_layout_at(context, card.stage, motion, time, card.composition)?;
    if group.alpha < 0.02 {
        return None;
    }
    let (x, y) = pointer;
    let mut top = group.y;
    for ((index, line), &height) in motion
        .text_segments
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            !s.is_disabled && !s.text.trim().is_empty() && time >= s.start && time <= s.end
        })
        .zip(&group.heights)
    {
        if y >= top - 16.0 && y <= top + height + 16.0 {
            let (placement, _) = outside_line(context, card, line, time, &group, top, height)?;
            let (ink, _) = placement.layout.pixel_extents();
            let mut left = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            let mut upper = f64::INFINITY;
            let mut lower = f64::NEG_INFINITY;
            for px in [ink.x(), ink.x() + ink.width()] {
                for py in [ink.y(), ink.y() + ink.height()] {
                    let (u, v) = placement.to_stage.transform_point(px.into(), py.into());
                    left = left.min(u);
                    right = right.max(u);
                    upper = upper.min(v);
                    lower = lower.max(v);
                }
            }
            // Any of the four mid-edge grips is a press target, not just the
            // bar under the text.
            let centre_x = (left + right) * 0.5;
            let centre_y = (upper + lower) * 0.5;
            let grip = ((x - centre_x).abs() <= 14.0
                && ((y >= upper - 13.0 && y <= upper - 5.0)
                    || (y >= lower + 5.0 && y <= lower + 13.0)))
                || ((y - centre_y).abs() <= 14.0
                    && ((x >= left - 13.0 && x <= left - 5.0)
                        || (x >= right + 5.0 && x <= right + 13.0)));
            if grip || (x >= left - 6.0 && x <= right + 6.0 && y >= upper - 5.0 && y <= lower + 5.0)
            {
                return Some((index, [left, upper, right - left, lower - upper]));
            }
        }
        top += height;
    }
    None
}

#[derive(Clone, Copy)]
pub(super) struct TextDrag {
    pub origin: (f64, f64),
    pub point: (f64, f64),
    pub card_offset: (f64, f64),
    goal: (f64, f64),
    pub target: (u8, u8),
    outline: [f64; 4],
    /// The grabbed title's bounds at press time, so the selection box and its
    /// grips follow the text under the pointer.
    grab: [f64; 4],
}

/// Top and bottom titles only centre along their edge: the inspector hides the
/// Start/Horizontal/End row for those anchors, so a manual drag pulls any
/// start/end phase a legacy file may carry back to the centre.
fn supported_alignment(edge: u8, alignment: u8) -> u8 {
    if edge % 2 == 1 {
        1
    } else {
        alignment.min(2)
    }
}

fn card_offset(stage: MotionStage, group: &OutsideTextLayout) -> (f64, f64) {
    (
        (group.card_stage.center_x - stage.center_x) / stage.bounds_w.max(1.0),
        (group.card_stage.center_y - stage.center_y) / stage.bounds_h.max(1.0),
    )
}

fn drop_zone(stage: MotionStage, point: (f64, f64), previous: u8) -> (u8, u8) {
    let x = (point.0 - stage.center_x) / stage.bounds_w.max(1.0);
    let y = (point.1 - stage.center_y) / stage.bounds_h.max(1.0);
    // A little hysteresis keeps a diagonal drag from alternating between edges.
    let distances = [-x, -y, x, y];
    let mut edge = previous.min(3) as usize;
    for (candidate, distance) in distances.iter().enumerate() {
        if *distance > distances[edge] + 0.025 {
            edge = candidate;
        }
    }
    let along = if edge % 2 == 0 { y } else { x };
    let alignment = ((along + 0.5) * 3.0).floor().clamp(0.0, 2.0) as u8;
    (edge as u8, supported_alignment(edge as u8, alignment))
}

impl TextDrag {
    pub fn offset(self, card: CardLayout) -> (f64, f64) {
        (
            (self.point.0 - self.origin.0) / card.stage.bounds_w.max(1.0),
            (self.point.1 - self.origin.1) / card.stage.bounds_h.max(1.0),
        )
    }

    pub fn begin(
        cr: &Context,
        card: CardLayout,
        motion: &MotionState,
        time: f64,
        origin: (f64, f64),
    ) -> Option<Self> {
        let (index, bounds) = hovered_text(cr, card, motion, time, origin)?;
        let group = outside_text_layout_at(cr, card.stage, motion, time, card.composition)?;
        let format = &motion.text_segments[index].format;
        let offset = card_offset(card.stage, &group);
        let edge = format.outside_anchor.min(3);
        Some(Self {
            origin,
            point: origin,
            card_offset: offset,
            goal: offset,
            target: (edge, supported_alignment(edge, format.outside_alignment)),
            outline: group.drop_outline(card.stage, edge),
            grab: bounds,
        })
    }

    pub fn update(
        &mut self,
        cr: &Context,
        card: CardLayout,
        motion: &MotionState,
        time: f64,
        dx: f64,
        dy: f64,
    ) {
        self.point = (self.origin.0 + dx, self.origin.1 + dy);
        let target = drop_zone(card.stage, self.point, self.target.0);
        if target == self.target {
            return;
        }
        let mut candidate = motion.clone();
        for line in &mut candidate.text_segments {
            line.format.outside_anchor = target.0;
            line.format.outside_alignment = target.1;
            line.format.outside_from_anchor = None;
        }
        if let Some(group) =
            outside_text_layout_at(cr, card.stage, &candidate, time, card.composition)
        {
            self.target = target;
            self.goal = card_offset(card.stage, &group);
            self.outline = group.drop_outline(card.stage, target.0);
        }
    }

    pub fn advance(&mut self, elapsed: f64) -> bool {
        if self.card_offset == self.goal {
            return false;
        }
        let dx = self.goal.0 - self.card_offset.0;
        let dy = self.goal.1 - self.card_offset.1;
        let mix = 1.0 - (-elapsed / 0.085).exp();
        if dx.hypot(dy) < 0.0005 {
            self.card_offset = self.goal;
        } else {
            self.card_offset.0 += dx * mix;
            self.card_offset.1 += dy * mix;
        }
        true
    }

    pub fn draw(self, cr: &Context, card: CardLayout, motion: &MotionState, time: f64) {
        let Some(mut group) =
            outside_text_layout_at(cr, card.stage, motion, time, card.composition)
        else {
            return;
        };
        let _ = cr.save();
        cr.new_path();
        let [x, y, w, h] = self.outline;
        rounded_rectangle(cr, x, y, w, h, 8.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.32);
        cr.set_line_width(2.0);
        let _ = cr.stroke_preserve();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.72);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        let dx = self.point.0 - self.origin.0;
        let dy = self.point.1 - self.origin.1;
        group.x += dx;
        group.y += dy;
        paint_outside_motion_text(cr, card, card.stage, motion, time, &group);
        draw_text_grips(
            cr,
            [
                self.grab[0] + dx,
                self.grab[1] + dy,
                self.grab[2],
                self.grab[3],
            ],
        );
        let _ = cr.restore();
    }
}

impl OutsideTextLayout {
    fn drop_outline(&self, stage: MotionStage, edge: u8) -> [f64; 4] {
        let margin = stage.bounds_w.min(stage.bounds_h) * 0.06;
        if edge % 2 == 0 {
            [
                self.x,
                stage.center_y - stage.bounds_h * 0.5 + margin,
                self.text_width,
                stage.bounds_h - 2.0 * margin,
            ]
        } else {
            [
                stage.center_x - stage.bounds_w * 0.5 + margin,
                self.y,
                stage.bounds_w - 2.0 * margin,
                self.heights.iter().sum(),
            ]
        }
    }
}

pub(super) fn draw_text_hover(cr: &Context, bounds: [f64; 4]) {
    draw_text_grips(cr, bounds);
}

/// The selection box with a handle at every mid-edge, so hovering or holding a
/// title advertises the drag the way the rest of the canvas advertises its
/// controls. The handles are just the box's own pill, repeated.
fn draw_text_grips(cr: &Context, [x, y, w, h]: [f64; 4]) {
    let _ = cr.save();
    rounded_rectangle(cr, x - 4.0, y - 4.0, w + 8.0, h + 8.0, 9.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
    cr.set_line_width(2.5);
    let _ = cr.stroke_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.48);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
    let (centre_x, centre_y) = (x + w * 0.5, y + h * 0.5);
    for (grip_x, grip_y, grip_w, grip_h) in [
        (centre_x - 12.0, y - 11.0, 24.0, 4.0),
        (centre_x - 12.0, y + h + 7.0, 24.0, 4.0),
        (x - 11.0, centre_y - 12.0, 4.0, 24.0),
        (x + w + 7.0, centre_y - 12.0, 4.0, 24.0),
    ] {
        rounded_rectangle(cr, grip_x, grip_y, grip_w, grip_h, 2.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.75);
        let _ = cr.fill();
    }
    let _ = cr.restore();
}

fn paint_outside_motion_text(
    context: &Context,
    card: CardLayout,
    _stage: MotionStage,
    motion: &MotionState,
    time: f64,
    group: &OutsideTextLayout,
) {
    let mut y = group.y;
    for (segment, height) in motion
        .text_segments
        .iter()
        .filter(|s| !s.is_disabled && !s.text.trim().is_empty() && time >= s.start && time <= s.end)
        .zip(&group.heights)
    {
        if let Some((mut placement, frame)) =
            outside_line(context, card, segment, time, group, y, *height)
        {
            if let Some(frame) = frame {
                let _ = context.save();
                context.transform(placement.to_stage);
                placement.to_stage = Matrix::identity();
                paint_text_effect(
                    context,
                    &placement.layout,
                    frame,
                    placement.font_size,
                    || placement.paint(context),
                );
                let _ = context.restore();
            } else {
                placement.paint(context);
            }
        }
        y += height;
    }
}

/// Where a title's anchor lands in preview view coordinates, without its
/// entrance offset: the point a placement drag steers.
#[cfg(test)]
pub fn motion_text_anchor_view_point(
    card_layout: CardLayout,
    segment: &MotionTextSegment,
) -> Option<(f64, f64)> {
    let surface = ImageSurface::create(Format::ARgb32, 1, 1).ok()?;
    let context = Context::new(&surface).ok()?;
    let placement = motion_text_placement(&context, card_layout, segment, segment.start)?;
    Some(placement.anchor_view_point())
}

/// Whether a preview pointer is on the rendered text itself.
#[cfg(test)]
pub fn motion_text_contains_view_point(
    card_layout: CardLayout,
    segment: &MotionTextSegment,
    time: f64,
    view_x: f64,
    view_y: f64,
) -> bool {
    let Ok(surface) = ImageSurface::create(Format::ARgb32, 1, 1) else {
        return false;
    };
    let Ok(context) = Context::new(&surface) else {
        return false;
    };
    let Some(placement) = motion_text_placement(&context, card_layout, segment, time) else {
        return false;
    };
    placement.contains_stage_point(view_x, view_y, placement.local_slop(6.0))
}
