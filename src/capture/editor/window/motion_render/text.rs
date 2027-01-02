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

    fn ink_stage_bounds(&self) -> Option<[f64; 4]> {
        let (ink, _) = self.layout.pixel_extents();
        if ink.width() <= 0 && ink.height() <= 0 {
            return None;
        }
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut top = f64::INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        for px in [f64::from(ink.x()), f64::from(ink.x() + ink.width())] {
            for py in [f64::from(ink.y()), f64::from(ink.y() + ink.height())] {
                let (u, v) = self.to_stage.transform_point(px, py);
                left = left.min(u);
                right = right.max(u);
                top = top.min(v);
                bottom = bottom.max(v);
            }
        }
        Some([
            left,
            top,
            (right - left).max(1.0),
            (bottom - top).max(1.0),
        ])
    }

    fn visual_stage_bounds(&self, stage: MotionStage) -> Option<[f64; 4]> {
        title_hover_bounds(stage, self.ink_stage_bounds()?)
    }

    fn caret_stage_line(&self, byte: usize, text: &str) -> ((f64, f64), (f64, f64)) {
        let unit = f64::from(pango::SCALE);
        let layout_text = self.layout.text();
        let mut clamped = byte.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let mut offset = if text.is_empty() { 0 } else { clamped };
        offset = offset.min(layout_text.len());
        while offset > 0 && !layout_text.is_char_boundary(offset) {
            offset -= 1;
        }
        let rect = self.layout.index_to_pos(offset as i32);
        let left = rect.x().min(rect.x() + rect.width());
        let x = f64::from(left) / unit;
        let top = f64::from(rect.y()) / unit;
        let bottom = top + f64::from(rect.height().max(1)) / unit;
        (
            self.to_stage.transform_point(x, top),
            self.to_stage.transform_point(x, bottom),
        )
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

fn motion_text_weight(bold: bool, weight: u16) -> pango::Weight {
    if bold {
        pango::Weight::Bold
    } else {
        match weight {
            0..=349 => pango::Weight::Light,
            350..=449 => pango::Weight::Normal,
            450..=599 => pango::Weight::Medium,
            600..=699 => pango::Weight::Semibold,
            _ => pango::Weight::Bold,
        }
    }
}

fn motion_text_layout(
    context: &Context,
    format: &MotionTextFormat,
    text: &str,
    font_size: f64,
    wrap_width: f64,
) -> pango::Layout {
    crate::capture::editor::ui_support::use_bundled_fonts();
    let layout = pangocairo::functions::create_layout(context);
    let mut description = pango::FontDescription::new();
    description.set_family(&format.font_family);
    description.set_absolute_size(font_size * f64::from(pango::SCALE));
    description.set_weight(motion_text_weight(format.bold, format.weight));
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
    if !format.word_styles.is_empty() && !text.is_empty() {
        // Attribute runs cover every byte, with whitespace inheriting the base
        // format, so overlapping Pango attributes never fight over a range.
        let attributes = pango::AttrList::new();
        let spans = crate::recording::editor::model::motion_text_word_spans(text);
        let mut runs: Vec<(usize, usize, Option<usize>)> = Vec::new();
        let mut cursor = 0usize;
        for (word, &(start, end)) in spans.iter().enumerate() {
            if cursor < start {
                runs.push((cursor, start, None));
            }
            runs.push((start, end, Some(word)));
            cursor = end;
        }
        if cursor < text.len() {
            runs.push((cursor, text.len(), None));
        }
        for (start, end, word) in runs {
            if start >= end {
                continue;
            }
            let style = word.and_then(|index| format.word_styles.get(index));
            let family = style
                .and_then(|style| style.font_family.as_deref())
                .unwrap_or(&format.font_family);
            let word_font = (font_size
                * style.and_then(|style| style.size_scale).unwrap_or(1.0))
                .max(1.0);
            let own_weight = style.and_then(|style| style.weight);
            // A word's own weight beats the line's Bold.
            let bold = style
                .and_then(|style| style.bold)
                .unwrap_or(format.bold && own_weight.is_none());
            let weight = own_weight.unwrap_or(format.weight);
            let italic = style
                .and_then(|style| style.italic)
                .unwrap_or(format.italic);
            let spacing = style
                .and_then(|style| style.letter_spacing)
                .unwrap_or(format.letter_spacing);
            let color = style
                .and_then(|style| style.color)
                .unwrap_or([format.color[0], format.color[1], format.color[2]]);
            let start = start as u32;
            let end = end as u32;
            let mut family_attr = pango::AttrString::new_family(family);
            family_attr.set_start_index(start);
            family_attr.set_end_index(end);
            attributes.insert(family_attr);
            let mut color_attr = pango::AttrColor::new_foreground(
                (color[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
                (color[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
                (color[2].clamp(0.0, 1.0) * 65535.0).round() as u16,
            );
            color_attr.set_start_index(start);
            color_attr.set_end_index(end);
            attributes.insert(color_attr);
            let mut size_attr = pango::AttrSize::new_size_absolute(
                (word_font * f64::from(pango::SCALE)).round() as i32,
            );
            size_attr.set_start_index(start);
            size_attr.set_end_index(end);
            attributes.insert(size_attr);
            let mut weight_attr =
                pango::AttrInt::new_weight(motion_text_weight(bold, weight));
            weight_attr.set_start_index(start);
            weight_attr.set_end_index(end);
            attributes.insert(weight_attr);
            let mut style_attr = pango::AttrInt::new_style(if italic {
                pango::Style::Italic
            } else {
                pango::Style::Normal
            });
            style_attr.set_start_index(start);
            style_attr.set_end_index(end);
            attributes.insert(style_attr);
            let mut spacing_attr = pango::AttrInt::new_letter_spacing(
                (spacing * word_font * f64::from(pango::SCALE)).round() as i32,
            );
            spacing_attr.set_start_index(start);
            spacing_attr.set_end_index(end);
            attributes.insert(spacing_attr);
        }
        layout.set_attributes(Some(&attributes));
    } else if format.letter_spacing.abs() > 1e-6 {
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
    // Lines break between words only; a word is never split or hyphenated.
    layout.set_wrap(pango::WrapMode::Word);
    if wrap_width > 0.0 {
        layout.set_width((wrap_width * f64::from(pango::SCALE)).round() as i32);
    } else if layout.line_count() > 1 {
        let (_, logical) = layout.pixel_extents();
        let slack = motion_text_wrap_slack(format, font_size).ceil() as i32;
        layout.set_width((logical.width() + slack) * pango::SCALE);
    }
    layout
}

/// Room a line needs past its measured width: Pango wraps against the spacing
/// after the last letter too, which the measured width leaves out.
fn motion_text_wrap_slack(format: &MotionTextFormat, font_size: f64) -> f64 {
    let spacing = format
        .word_styles
        .iter()
        .fold(format.letter_spacing, |widest, style| {
            let own = style.letter_spacing.unwrap_or(format.letter_spacing);
            widest.max(own * style.size_scale.unwrap_or(1.0))
        });
    spacing.max(0.0) * font_size + 2.0
}

/// The width at which `text` breaks only where its author broke it, and the
/// width its longest unbreakable word needs.
fn motion_text_natural_widths(
    context: &Context,
    format: &MotionTextFormat,
    text: &str,
    font_size: f64,
) -> (f64, f64) {
    let slack = motion_text_wrap_slack(format, font_size);
    let rows = text.split('\n').count() as i32;
    let free = motion_text_layout(context, format, text, font_size, 0.0);
    let mut line = f64::from(free.pixel_size().0) + slack;
    for _ in 0..8 {
        if motion_text_layout(context, format, text, font_size, line).line_count() <= rows {
            break;
        }
        line += font_size * 0.25;
    }
    // In a box a hair wide, every word takes a row of its own.
    let words = motion_text_layout(context, format, text, font_size, 1.0);
    words.set_alignment(pango::Alignment::Left);
    (line, f64::from(words.pixel_size().0) + slack)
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
    // Anchor and scale against the stable logical line box rather than glyph
    // ink. Ink extents change with ascenders, descenders, and side bearings on
    // every keystroke, which made the title wobble while the user typed.
    let left = f64::from(logical.x()) - outline;
    let top = f64::from(logical.y()) - outline;
    let right = f64::from(logical.x() + logical.width()) + outline;
    let bottom = f64::from(logical.y() + logical.height()) + outline + shadow;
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
    // Edge clamping still uses the bright ink bounds so the title can reach
    // the frame edge; interior positions stay fixed to the stable logical box.
    let scaled_rotation = motion_text_box_matrix(0.0, 0.0, box_w, box_h, format.rotation, scale);
    let logical_center = (
        f64::from(logical.x()) + f64::from(logical.width()) * 0.5,
        f64::from(logical.y()) + f64::from(logical.height()) * 0.5,
    );
    let logical_center_scaled =
        scaled_rotation.transform_point(logical_center.0, logical_center.1);
    let ink_corners = [
        (
            f64::from(ink.x()) - outline,
            f64::from(ink.y()) - outline,
        ),
        (
            f64::from(ink.x() + ink.width()) + outline,
            f64::from(ink.y()) - outline,
        ),
        (
            f64::from(ink.x() + ink.width()) + outline,
            f64::from(ink.y() + ink.height()) + outline + shadow,
        ),
        (
            f64::from(ink.x()) - outline,
            f64::from(ink.y() + ink.height()) + outline + shadow,
        ),
    ];
    let ink_offsets = ink_corners.map(|(x, y)| {
        let point = scaled_rotation.transform_point(x, y);
        (
            point.0 - logical_center_scaled.0,
            point.1 - logical_center_scaled.1,
        )
    });
    let ink_min_x = ink_offsets
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let ink_max_x = ink_offsets
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let ink_min_y = ink_offsets
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let ink_max_y = ink_offsets
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let position_range = [
        (
            inset - ink_min_x,
            reference.width - inset - ink_max_x,
        ),
        (
            inset - ink_min_y,
            reference.height - inset - ink_max_y,
        ),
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
        context.set_line_join(cairo::LineJoin::Round);
        context.set_line_cap(cairo::LineCap::Round);
        let outline = self.format.outline_width * self.font_size;
        context.set_line_width(outline.max(0.0));
        let has_word_paint = self
            .format
            .word_styles
            .iter()
            .any(|style| style.color.is_some() || style.shadow.is_some());
        if has_word_paint {
            self.paint_word_runs(context, alpha, format_color, outline);
        } else {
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
        }
        let _ = context.restore();
    }

    /// Paint word overrides without rectangle-clipping glyph colours: Pango
    /// colours each shaped run directly, so a styled word can never repaint a
    /// neighbour or a descender from the line above. Shadows and outlines are
    /// drawn underneath first, then the coloured fill is laid over them.
    fn paint_word_runs(
        &self,
        context: &Context,
        alpha: f64,
        base_color: [f64; 4],
        outline: f64,
    ) {
        let text = self.layout.text();
        let spans = crate::recording::editor::model::motion_text_word_spans(&text);
        if spans.is_empty() {
            return;
        }
        context.push_group();
        let pad_x = outline.max(0.0) + self.font_size * 0.08;
        let pad_y = outline.max(0.0);
        for (word, (start, end)) in spans.into_iter().enumerate() {
            let style = self.format.word_styles.get(word);
            let color = style
                .and_then(|style| style.color)
                .unwrap_or([base_color[0], base_color[1], base_color[2]]);
            let shadow = style
                .and_then(|style| style.shadow)
                .unwrap_or(self.format.shadow);
            if !shadow && outline <= 0.0 {
                continue;
            }
            let rects = motion_text_word_clip_rects(&self.layout, start, end);
            if rects.is_empty() {
                continue;
            }
            let _ = context.save();
            let shadow_pad = if shadow {
                self.font_size * 0.06
            } else {
                0.0
            };
            for (x, y, width, height) in rects {
                context.rectangle(
                    x - pad_x,
                    y - pad_y,
                    width + pad_x * 2.0,
                    height + pad_y * 2.0 + shadow_pad,
                );
            }
            context.clip();
            if shadow {
                let _ = context.save();
                context.translate(0.0, self.font_size * 0.06);
                context.set_source_rgba(0.0, 0.0, 0.0, 0.42);
                context.new_path();
                pangocairo::functions::layout_path(context, &self.layout);
                if outline > 0.0 {
                    let _ = context.stroke_preserve();
                }
                let _ = context.fill();
                let _ = context.restore();
            }
            if outline > 0.0 {
                context.set_source_rgb(color[0], color[1], color[2]);
                context.new_path();
                pangocairo::functions::layout_path(context, &self.layout);
                let _ = context.stroke();
            }
            let _ = context.restore();
        }
        context.set_source_rgb(1.0, 1.0, 1.0);
        context.new_path();
        context.move_to(0.0, 0.0);
        pangocairo::functions::show_layout(context, &self.layout);
        if let Ok(pattern) = context.pop_group() {
            let _ = context.set_source(&pattern);
            let _ = context.paint_with_alpha(alpha);
        }
    }
}

/// Paragraph-local clip rectangles for one word, split at wrapped lines.
fn motion_text_word_clip_rects(
    layout: &pango::Layout,
    start: usize,
    end: usize,
) -> Vec<(f64, f64, f64, f64)> {
    let unit = f64::from(pango::SCALE);
    let mut rects = Vec::new();
    for line_index in 0..layout.line_count() {
        let Some(line) = layout.line(line_index) else {
            continue;
        };
        let line_start = line.start_index().max(0) as usize;
        let line_end = line_start + line.length().max(0) as usize;
        if line_end <= start || line_start >= end {
            continue;
        }
        let from = start.max(line_start);
        let to = end.min(line_end);
        if to <= from {
            continue;
        }
        let row = layout.index_to_pos(line_start as i32);
        let top = f64::from(row.y()) / unit;
        let height = f64::from(row.height()) / unit;
        for pair in line.x_ranges(from as i32, to as i32).chunks_exact(2) {
            let (a, b) = (f64::from(pair[0]) / unit, f64::from(pair[1]) / unit);
            let x = a.min(b);
            let width = (b - a).abs();
            if width > 0.0 {
                rects.push((x, top, width, height));
            }
        }
    }
    rects
}

/// Draw every title. Card-attached titles follow the camera; Canvas titles are
/// a layer of their own and never inherit the image transform.
/// Text occupies a column outside the image. Only the card's center moves;
/// its composition scale stays identical to the frame without text.
struct OutsideTextLayout {
    indices: Vec<usize>,
    other_clips: Vec<OutsideTextLayout>,
    card_stage: MotionStage,
    text_width: f64,
    heights: Vec<f64>,
    font_size: f64,
    x: f64,
    y: f64,
    alpha: f64,
}

const GUIDE_MARGIN: f64 = 0.10;
const GUIDE_PADDING: f64 = 0.032;

const OUTSIDE_CARD_EASE: f64 = 0.4;

fn outside_card_stage(
    context: &Context,
    stage: MotionStage,
    motion: &MotionState,
    time: f64,
    composition: CompositionLayout,
    active: Option<&OutsideTextLayout>,
    pose: (MotionTransform, (f64, f64)),
) -> MotionStage {
    let mut previous: Option<&MotionTextSegment> = None;
    let mut next = None;
    for title in &motion.text_segments {
        if title.format.free_position || title.is_disabled || title.text.trim().is_empty() {
            continue;
        }
        if time < (title.start + title.end) * 0.5 {
            next = Some(title);
            break;
        }
        previous = Some(title);
    }

    let clear = |group: &OutsideTextLayout| clear_of_titles(motion, composition, group, pose);
    let settled = || active.map_or(stage, clear);
    let at = |title: &MotionTextSegment| {
        let middle = (title.start + title.end) * 0.5;
        outside_text_layout_at(context, stage, motion, middle, composition)
            .map_or(stage, |group| clear(&group))
    };
    let blend = |from: MotionStage, to: MotionStage, start: f64, end: f64| {
        let t = ((time - start) / (end - start).max(f64::EPSILON)).clamp(0.0, 1.0);
        let mix = t * t * (3.0 - 2.0 * t);
        MotionStage {
            center_x: from.center_x + (to.center_x - from.center_x) * mix,
            center_y: from.center_y + (to.center_y - from.center_y) * mix,
            ..stage
        }
    };
    if let (Some(left), Some(right)) = (previous, next) {
        let gap = right.start - left.end;
        if (0.0..2.0 * OUTSIDE_CARD_EASE).contains(&gap) {
            let extra = (OUTSIDE_CARD_EASE - gap).max(0.0) * 0.5;
            let (from, to) = (at(left), at(right));
            let mut before = extra.min(left.duration() * 0.5);
            let mut after = extra.min(right.duration() * 0.5);
            // On one side, ease while the title that needs less room is not
            // the one showing, so the card never crosses the wider one.
            if left.format.outside_anchor == right.format.outside_anchor {
                let reach = |at: MotionStage| {
                    (at.center_x - stage.center_x).abs() + (at.center_y - stage.center_y).abs()
                };
                if reach(to) >= reach(from) {
                    (before, after) = ((extra * 2.0).min(left.duration() * 0.5), 0.0);
                } else {
                    (before, after) = (0.0, (extra * 2.0).min(right.duration() * 0.5));
                }
            }
            let (start, end) = (left.end - before, right.start + after);
            if time >= start && time <= end {
                return blend(from, to, start, end);
            }
            return settled();
        }
    }
    if active.is_some() {
        return settled();
    }
    if let Some(left) = previous {
        if time > left.end && time < left.end + OUTSIDE_CARD_EASE {
            return blend(at(left), stage, left.end, (left.end + OUTSIDE_CARD_EASE).min(motion.duration));
        }
    }
    if let Some(right) = next {
        if time < right.start && time > right.start - OUTSIDE_CARD_EASE {
            return blend(stage, at(right), (right.start - OUTSIDE_CARD_EASE).max(0.0), right.start);
        }
    }
    stage
}

/// The space kept between a title and the card, as a part of the font size,
/// however small the Gap is set. It covers the card's frame too.
const MIN_OUTSIDE_GAP: f64 = 0.5;

fn outside_gap(format: &MotionTextFormat, font_size: f64) -> f64 {
    font_size * (format.outside_gap / 100.0).clamp(MIN_OUTSIDE_GAP, 3.0)
}

/// The widest the automatic column of a side title grows before a line wraps
/// at its words, as a part of the frame: the widest the Width control sets.
/// A single word may take more.
const OUTSIDE_AUTO_WIDTH: f64 = 0.45;

/// Room the placement's fit keeps beside a line: its inset and outline on both
/// sides. With less, the line would be drawn smaller than its neighbours.
fn outside_line_pad(format: &MotionTextFormat, font_size: f64) -> f64 {
    font_size * (0.06 + format.outline_width.max(0.0)) + 1.0
}

/// The width one line wraps at inside a column `width` wide. Measuring and
/// painting share it, so a line takes the rows that were reserved for it.
fn outside_wrap_width(format: &MotionTextFormat, font_size: f64, width: f64) -> f64 {
    (width - outside_line_pad(format, font_size)).max(width * MIN_MOTION_TEXT_WIDTH)
}

/// Where the card stands for `group`, moved on as far as its camera pose needs:
/// a zoomed or tilted card reaches past the level one the layout measured, and
/// a title never lies on the card.
fn clear_of_titles(
    motion: &MotionState,
    composition: CompositionLayout,
    group: &OutsideTextLayout,
    (transform, anchor): (MotionTransform, (f64, f64)),
) -> MotionStage {
    let mut stage = group.card_stage;
    let Some(first) = group.indices.first().map(|&index| &motion.text_segments[index]) else {
        return stage;
    };
    let (x, y, width, height) =
        CardLayout::new(composition, stage, transform, anchor).view_bounds();
    // The column's own edges; `font_size` is what the gap was measured in.
    let gap = outside_gap(&first.format, group.font_size);
    match first.format.outside_anchor.min(3) {
        0 => stage.center_x += (group.x + group.text_width + gap - x).max(0.0),
        2 => stage.center_x += (group.x - gap - (x + width)).min(0.0),
        1 => stage.center_y += (group.y + group.heights.iter().sum::<f64>() + gap - y).max(0.0),
        _ => stage.center_y += (group.y - gap - (y + height)).min(0.0),
    }
    stage
}

/// At a shared endpoint the incoming title owns the frame. Keep stacked
/// lines together and use the same set for measuring, painting and picking.
fn outside_lines_at(
    motion: &MotionState,
    time: f64,
) -> impl Iterator<Item = (usize, &MotionTextSegment)> {
    let lines = motion.text_segments.iter().enumerate().filter(move |(_, s)| {
        !s.format.free_position && text_segment_is_active(s, time)
    });
    let incoming = lines.clone().any(|(_, s)| s.start == time);
    lines.filter(move |(_, s)| !incoming || s.start == time)
}

fn outside_text_layout_at(
    context: &Context,
    stage: MotionStage,
    motion: &MotionState,
    time: f64,
    composition: CompositionLayout,
) -> Option<OutsideTextLayout> {
    outside_text_layout_for_target(context, stage, motion, time, composition, None)
}

fn outside_text_layout_for_target(
    context: &Context,
    stage: MotionStage,
    motion: &MotionState,
    time: f64,
    composition: CompositionLayout,
    target: Option<(usize, (u8, u8))>,
) -> Option<OutsideTextLayout> {
    // One clip owns one column, regardless of which line was grabbed.
    let mut clips: Vec<Vec<usize>> = Vec::new();
    for (index, line) in outside_lines_at(motion, time) {
        if let Some(indices) = clips.iter_mut().find(|ids| line.same_group(&motion.text_segments[ids[0]])) {
            indices.push(index);
        } else {
            clips.push(vec![index]);
        }
    }
    let mut groups = clips.into_iter().filter_map(|indices| {
        let format = &motion.text_segments[indices[0]].format;
        let edge = format.outside_anchor.min(3);
        let dragged = target.filter(|(index, _)| indices.contains(index));
        let stop = dragged.map_or(
            (edge, supported_alignment(edge, format.outside_alignment)),
            |(_, stop)| stop,
        );
        outside_stack_layout(
            context, stage, motion, composition, indices, stop, dragged.is_none(),
        )
    });
    let mut first = groups.next()?;
    first.other_clips.extend(groups);
    Some(first)
}

fn outside_stack_layout(
    context: &Context,
    stage: MotionStage,
    motion: &MotionState,
    composition: CompositionLayout,
    indices: Vec<usize>,
    (anchor, direction): (u8, u8),
    animate: bool,
) -> Option<OutsideTextLayout> {
    let first = &motion.text_segments[*indices.first()?];
    let side = anchor == 0 || anchor == 2;
    // Reserve the outer strip for the eight stops, then inset the text
    // within its guide. Use stage units so a drop stays put at export scale.
    let unit = stage.bounds_w.min(stage.bounds_h);
    let inset = unit * (GUIDE_MARGIN + GUIDE_PADDING);
    let font_size = stage.bounds_h * 0.06;
    let gap = outside_gap(&first.format, font_size);
    let available = stage.bounds_w - 2.0 * inset;
    // Keep the paragraph box fixed across the row. Pango positions each line
    // inside it according to the sidebar, independently of the drop target.
    let auto = side && first.format.wrap_width <= 0.0;
    // The widest line as its author broke it, and the longest single word.
    let (mut natural, mut longest) = (0.0_f64, 0.0_f64);
    for &index in &indices {
        let s = &motion.text_segments[index];
        let size = font_size * s.size;
        let (line, word) =
            motion_text_natural_widths(context, &s.format, motion_text_content(s), size);
        let pad = outside_line_pad(&s.format, size);
        natural = natural.max(line + pad);
        longest = longest.max(word + pad);
    }
    let wanted = if !side {
        available
    } else if auto {
        natural.min(stage.bounds_w * OUTSIDE_AUTO_WIDTH)
    } else {
        stage.bounds_w * first.format.wrap_width.clamp(MIN_MOTION_TEXT_WIDTH, 0.6)
    };
    let mut text_width = wanted.max(longest).min(available);
    // Every line at one common scale, so the clip keeps its relative sizes.
    let measure = |width: f64, scale: f64| -> Vec<f64> {
        indices
            .iter()
            .map(|&index| {
                let s = &motion.text_segments[index];
                let size = font_size * scale * s.size;
                let layout = motion_text_layout(
                    context,
                    &s.format,
                    motion_text_content(s),
                    size,
                    outside_wrap_width(&s.format, size, width),
                );
                // The shadow falls below the line.
                let pad = outside_line_pad(&s.format, size) + size * 0.06;
                f64::from(layout.pixel_size().1).max(1.0) + pad
            })
            .collect()
    };
    let room = stage.bounds_h - inset * 2.0;
    // Only a word wider than the whole frame shrinks the letters across.
    let mut scale = (available / longest.max(1.0)).min(1.0);
    let mut heights = measure(text_width, scale);
    // A column too tall for the frame takes its full width before shrinking.
    if auto && heights.iter().sum::<f64>() > room {
        text_width = available;
        heights = measure(text_width, scale);
    }
    for _ in 0..8 {
        let total: f64 = heights.iter().sum();
        if total <= room {
            break;
        }
        // Smaller letters also fill fewer rows, so height falls with the square.
        scale *= (room / total.max(1.0)).sqrt().min(0.95);
        heights = measure(text_width, scale);
    }
    let squeeze = (room / heights.iter().sum::<f64>().max(1.0)).min(1.0);
    scale *= squeeze;
    for height in &mut heights {
        *height *= squeeze;
    }
    let total: f64 = heights.iter().sum();
    let left = stage.center_x - stage.bounds_w * 0.5;
    let top = stage.center_y - stage.bounds_h * 0.5;
    let base = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
    let (image_left, image_top) = base.project(0.0, 0.0);
    let (image_right, image_bottom) = base.project(base.img_w(), base.img_h());
    let align = f64::from(direction.min(2)) / 2.0;
    let side_y = top + inset + (stage.bounds_h - inset * 2.0 - total) * align;
    let (x, y) = match anchor {
        0 => (left + inset, side_y),
        1 => (left + inset, top + inset),
        2 => (left + stage.bounds_w - inset - text_width, side_y),
        _ => (left + inset, top + stage.bounds_h - inset - total),
    };
    let (dx, dy) = match anchor {
        0 => (x + text_width + gap - image_left, 0.0),
        1 => (0.0, y + total + gap - image_top),
        2 => (x - gap - image_right, 0.0),
        _ => (0.0, y - gap - image_bottom),
    };
    let mut result = OutsideTextLayout {
        indices,
        other_clips: Vec::new(),
        card_stage: MotionStage {
            center_x: stage.center_x + dx,
            center_y: stage.center_y + dy,
            ..stage
        },
        text_width,
        heights,
        font_size: font_size * scale,
        x,
        y,
        alpha: 1.0,
    };
    if !animate {
        return Some(result);
    }
    if let Some(from) = first.format.outside_from_anchor {
        let alignment = first.format.outside_from_alignment.unwrap_or(direction);
        if let Some(old) = outside_stack_layout(
            context, stage, motion, composition, result.indices.clone(), (from, alignment), false,
        ) {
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
    let column = group.text_width.max(1e-6);
    let box_w = outside_wrap_width(&segment.format, group.font_size * segment.size, column);
    text.format.wrap_width = box_w / column;
    text.format.color[3] *= group.alpha;
    let mut reference = card;
    reference.stage = MotionStage::rect_at(group.x, y, group.text_width, height);
    let frame = TextEffectFrame::at(&text, time);
    // The per-unit painter applies every effect; the placement is the settled
    // title, also between the phases.
    text.animation = Effect::None;
    text.format.emphasis_animation = Effect::None;
    text.format.exit_animation = Effect::None;
    let mut placement = motion_text_placement(context, reference, &text, time)?;
    let (_, logical) = placement.layout.pixel_extents();
    let logical_center = f64::from(logical.x()) + f64::from(logical.width()) * 0.5;
    // The paragraph box is the wrap width, centred in the column.
    placement
        .to_stage
        .translate(logical_center - box_w * 0.5, 0.0);
    Some((placement, frame))
}

fn text_segment_is_active(segment: &MotionTextSegment, time: f64) -> bool {
    !segment.is_disabled && !segment.text.trim().is_empty() && time >= segment.start && time <= segment.end
}

/// Placement of one visible title at `time`, whether it sits on the card,
/// in the canvas, or in the outside title column.
fn visible_text_placement(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    index: usize,
) -> Option<MotionTextPlacement> {
    let segment = motion.text_segments.get(index)?;
    if !text_segment_is_active(segment, time) {
        return None;
    }
    if segment.format.free_position {
        let placement = motion_text_placement(context, card, segment, time)?;
        if placement.effective_alpha() < 0.02 {
            return None;
        }
        return Some(placement);
    }
    let group = outside_text_layout_at(context, card.stage, motion, time, card.composition)?;
    let group = group.stack_for(index)?;
    if group.alpha < 0.02 {
        return None;
    }
    let mut top = group.y;
    for (&i, &height) in group.indices.iter().zip(&group.heights) {
        if i == index {
            let (placement, _) = outside_line(context, card, segment, time, group, top, height)?;
            if placement.effective_alpha() < 0.02 {
                return None;
            }
            return Some(placement);
        }
        top += height;
    }
    None
}

pub(super) fn hovered_text(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    pointer: (f64, f64),
) -> Option<(usize, [f64; 4])> {
    let (x, y) = pointer;
    let layout = outside_text_layout_at(context, card.stage, motion, time, card.composition);
    for group in layout.iter().flat_map(OutsideTextLayout::stacks) {
        if group.alpha >= 0.02 {
            let mut top = group.y;
            for (&index, &height) in group.indices.iter().zip(&group.heights) {
                let line = &motion.text_segments[index];
                if y >= top - 16.0 && y <= top + height + 16.0 {
                    if let Some((placement, _)) =
                        outside_line(context, card, line, time, group, top, height)
                    {
                        if placement.effective_alpha() >= 0.02 {
                            if let Some([bx, by, bw, bh]) = placement.ink_stage_bounds() {
                                if x >= bx - 6.0
                                    && x <= bx + bw + 6.0
                                    && y >= by - 5.0
                                    && y <= by + bh + 5.0
                                {
                                    if let Some(bounds) = title_hover_bounds(card.stage, [bx, by, bw, bh]) {
                                        return Some((index, bounds));
                                    }
                                }
                            }
                        }
                    }
                }
                top += height;
            }
        }
    }
    for (index, segment) in motion
        .text_segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.format.free_position && text_segment_is_active(s, time))
    {
        let Some(placement) = motion_text_placement(context, card, segment, time) else {
            continue;
        };
        if placement.contains_stage_point(x, y, placement.local_slop(6.0)) {
            if let Some(bounds) = placement.visual_stage_bounds(card.stage) {
                return Some((index, bounds));
            }
        }
    }
    None
}

/// Tight stage-space ink bounds of the preferred active title, or the first
/// visible one when nothing is selected. Used by the empty-space drag hint.
pub(in crate::capture::editor::window) fn active_text_bounds(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    preferred: Option<usize>,
) -> Option<[f64; 4]> {
    if let Some(index) = preferred {
        if let Some(bounds) =
            visible_text_placement(context, card, motion, time, index).and_then(|p| p.visual_stage_bounds(card.stage))
        {
            return Some(bounds);
        }
    }
    for (index, segment) in motion.text_segments.iter().enumerate() {
        if !text_segment_is_active(segment, time) {
            continue;
        }
        if let Some(bounds) =
            visible_text_placement(context, card, motion, time, index).and_then(|p| p.visual_stage_bounds(card.stage))
        {
            return Some(bounds);
        }
    }
    None
}

/// Tight stage-space ink bounds of one title, for the inline editor outline.
pub(in crate::capture::editor::window) fn text_bounds_at(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    index: usize,
) -> Option<[f64; 4]> {
    visible_text_placement(context, card, motion, time, index)?.visual_stage_bounds(card.stage)
}

/// Caret byte offset nearest to a stage-space pointer on the given title.
pub(in crate::capture::editor::window) fn text_caret_index(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    index: usize,
    pointer: (f64, f64),
) -> Option<usize> {
    let placement = visible_text_placement(context, card, motion, time, index)?;
    let (x, y) = placement.to_local(pointer.0, pointer.1)?;
    let unit = f64::from(pango::SCALE);
    let (_, byte_index, trailing) = placement
        .layout
        .xy_to_index((x * unit).round() as i32, (y * unit).round() as i32);
    let text = &motion.text_segments.get(index)?.text;
    let mut cursor = byte_index.clamp(0, text.len() as i32) as usize;
    while cursor > 0 && !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    if trailing > 0 {
        if let Some(ch) = text[cursor..].chars().next() {
            cursor += ch.len_utf8();
        }
    }
    Some(cursor)
}

/// Stage-space caret line for a byte offset inside the given title.
pub(in crate::capture::editor::window) fn text_caret_line(
    context: &Context,
    card: CardLayout,
    motion: &MotionState,
    time: f64,
    index: usize,
    cursor: usize,
) -> Option<((f64, f64), (f64, f64))> {
    let placement = visible_text_placement(context, card, motion, time, index)?;
    let segment = motion.text_segments.get(index)?;
    Some(placement.caret_stage_line(cursor, &segment.text))
}

#[derive(Clone, Copy)]
pub(super) struct TextDrag {
    pub index: usize,
    pub origin: (f64, f64),
    pub point: (f64, f64),
    pub card_offset: (f64, f64),
    goal: (f64, f64),
    pub target: (u8, u8),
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
    pub fn begin(
        cr: &Context,
        card: CardLayout,
        motion: &MotionState,
        time: f64,
        origin: (f64, f64),
    ) -> Option<Self> {
        let (index, _) = hovered_text(cr, card, motion, time, origin)?;
        if motion.text_segments.get(index)?.format.free_position {
            return None;
        }
        let group = outside_text_layout_at(cr, card.stage, motion, time, card.composition)?;
        let format = &motion.text_segments[index].format;
        let offset = card_offset(card.stage, &group);
        let edge = format.outside_anchor.min(3);
        Some(Self {
            index,
            origin,
            point: origin,
            card_offset: offset,
            goal: offset,
            target: (edge, supported_alignment(edge, format.outside_alignment)),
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
        if let Some(group) = outside_text_layout_for_target(
            cr,
            card.stage,
            motion,
            time,
            card.composition,
            Some((self.index, target)),
        ) {
            self.target = target;
            self.goal = card_offset(card.stage, &group);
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
        let Some(group) = outside_text_layout_for_target(
            cr,
            card.stage,
            motion,
            time,
            card.composition,
            Some((self.index, self.target)),
        ) else {
            return;
        };
        if let Some(stack) = group.stack_for(self.index) {
            draw_text_hover(cr, stack.drop_outline(card.stage, self.target));
        }
        paint_outside_motion_text(cr, card, card.stage, motion, time, &group);
        draw_drop_targets(cr, card.stage, self.target);
    }
}

impl OutsideTextLayout {
    fn stacks(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(&self.other_clips)
    }

    fn stack_for(&self, index: usize) -> Option<&Self> {
        self.stacks().find(|stack| stack.indices.contains(&index))
    }

    fn drop_outline(&self, stage: MotionStage, (edge, direction): (u8, u8)) -> [f64; 4] {
        let unit = stage.bounds_w.min(stage.bounds_h);
        let pad = unit * GUIDE_PADDING;
        let left = stage.center_x - stage.bounds_w * 0.5;
        let top = stage.center_y - stage.bounds_h * 0.5;
        let margin = unit * GUIDE_MARGIN;
        if edge % 2 == 1 {
            let height = self.heights.iter().sum::<f64>();
            [
                left + margin,
                self.y - pad,
                stage.bounds_w - 2.0 * margin,
                height + 2.0 * pad,
            ]
        } else if direction == 1 {
            [
                left + pad,
                top + pad,
                stage.bounds_w - 2.0 * pad,
                stage.bounds_h - 2.0 * pad,
            ]
        } else {
            [
                self.x - pad,
                top + margin,
                self.text_width + 2.0 * pad,
                stage.bounds_h - 2.0 * margin,
            ]
        }
    }
}

// Padding belongs to the editor, not to the paragraph. Keep it in logical
// pixels even for large or wrapped titles. The preview inset outside the
// stage leaves room for the handle when the last line reaches the bottom.
fn title_hover_bounds(stage: MotionStage, [x, y, w, h]: [f64; 4]) -> Option<[f64; 4]> {
    let left = (x - 13.0).max(stage.center_x - stage.bounds_w * 0.5 + 2.0);
    let right = (x + w + 13.0).min(stage.center_x + stage.bounds_w * 0.5 - 2.0);
    let top = (y - 15.0).max(stage.center_y - stage.bounds_h * 0.5 + 2.0);
    let bottom = (y + h + 15.0).min(stage.center_y + stage.bounds_h * 0.5 - 2.0);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

pub(super) fn draw_text_hover(cr: &Context, [x, y, w, h]: [f64; 4]) {
    let radius = (w.min(h) * 0.22).clamp(8.0, 18.0);
    let _ = cr.save();
    cr.new_path();
    rounded_rectangle(cr, x, y, w, h, radius);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.38);
    cr.set_line_width(4.0);
    let _ = cr.stroke();
    cr.new_path();
    rounded_rectangle(cr, x, y, w, h, radius);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.82);
    cr.set_line_width(2.0);
    let _ = cr.stroke();
    let _ = cr.restore();
}

/// Pill handle centered under a title, hinting that it can be dragged.
pub(in crate::capture::editor::window) fn draw_text_drag_bar(cr: &Context, [x, y, w, h]: [f64; 4]) {
    let width = (w * 0.48).clamp(36.0, 160.0);
    let height = (h * 0.115).clamp(6.0, 12.0);
    let gap = (h * 0.025).clamp(2.0, 4.0);
    let bar_x = x + (w - width) * 0.5;
    let bar_y = y + h + gap;
    let _ = cr.save();
    let halo = 1.4;
    cr.new_path();
    rounded_rectangle(
        cr,
        bar_x - halo,
        bar_y - halo,
        width + halo * 2.0,
        height + halo * 2.0,
        (height + halo * 2.0) * 0.5,
    );
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.42);
    let _ = cr.fill();
    cr.new_path();
    rounded_rectangle(cr, bar_x, bar_y, width, height, height * 0.5);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.88);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Inline editing caret in stage space, with a dark halo so it reads on any
/// background.
pub(in crate::capture::editor::window) fn draw_text_caret(
    cr: &Context,
    ((x0, y0), (x1, y1)): ((f64, f64), (f64, f64)),
) {
    let _ = cr.save();
    cr.new_path();
    cr.move_to(x0, y0);
    cr.line_to(x1, y1);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
    cr.set_line_width(3.6);
    cr.set_line_cap(cairo::LineCap::Round);
    let _ = cr.stroke();
    cr.new_path();
    cr.move_to(x0, y0);
    cr.line_to(x1, y1);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.set_line_width(1.9);
    cr.set_line_cap(cairo::LineCap::Round);
    let _ = cr.stroke();
    let _ = cr.restore();
}

/// One horizontal stop on each row and three vertical stops on each side.
fn draw_drop_targets(cr: &Context, stage: MotionStage, target: (u8, u8)) {
    let _ = cr.save();
    let inset = (stage.bounds_w.min(stage.bounds_h) * 0.06).min(24.0);
    let dx = stage.bounds_w * 0.5 - inset;
    let dy = stage.bounds_h * 0.5 - inset;
    let pill = |id, x: f64, y: f64, vertical| {
        let active = id == target;
        let (length, thickness) = if active { (38.0, 8.0) } else { (27.0, 5.0) };
        let (w, h) = if vertical {
            (thickness, length)
        } else {
            (length, thickness)
        };
        cr.new_path();
        rounded_rectangle(cr, x - w * 0.5, y - h * 0.5, w, h, thickness * 0.5);
        if active {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.98);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.36);
            cr.set_line_width(1.6);
            let _ = cr.stroke();
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.2);
            let _ = cr.fill();
        }
    };
    pill((1, 1), stage.center_x, stage.center_y - dy, false);
    pill((3, 1), stage.center_x, stage.center_y + dy, false);
    for (direction, offset) in [(0, -0.24), (1, 0.0), (2, 0.24)] {
        let y = stage.center_y + offset * stage.bounds_h;
        pill((0, direction), stage.center_x - dx, y, true);
        pill((2, direction), stage.center_x + dx, y, true);
    }
    let _ = cr.restore();
}

/// Paint a title whose position is free on the canvas or image. Emphasis and
/// exit effects run through the shared per-unit painter; entrances keep the
/// placement's own alpha/offset/reveal path.
fn paint_free_motion_text(
    context: &Context,
    card_layout: CardLayout,
    segment: &MotionTextSegment,
    time: f64,
) {
    let frame = TextEffectFrame::at(segment, time);
    let mut text = segment.clone();
    text.animation = Effect::None;
    text.format.emphasis_animation = Effect::None;
    text.format.exit_animation = Effect::None;
    let Some(mut placement) = motion_text_placement(context, card_layout, &text, time) else {
        return;
    };
    let Some(frame) = frame else {
        placement.paint(context);
        return;
    };
    let _ = context.save();
    if let Some(card) = placement.reference.card {
        let points = [
            card.project(0.0, 0.0),
            card.project(card.img_w(), 0.0),
            card.project(card.img_w(), card.img_h()),
            card.project(0.0, card.img_h()),
        ];
        path_through_points(context, &points);
        context.clip();
        context.new_path();
        placement.reference.card = None;
    }
    context.transform(placement.to_stage);
    placement.to_stage = Matrix::identity();
    let under = title_underlay(segment, frame, time);
    paint_animated_title(context, &placement, frame, under);
    let _ = context.restore();
}

/// Grow and Shrink run underneath either transition, with their own grouping.
fn title_underlay(
    segment: &MotionTextSegment,
    frame: TextEffectFrame,
    time: f64,
) -> Option<TextEffectFrame> {
    (frame.phase != 1 && segment.scales_over_clip())
        .then(|| TextEffectFrame::emphasis(segment, time))
        .flatten()
}

fn paint_animated_title(
    context: &Context,
    placement: &MotionTextPlacement,
    frame: TextEffectFrame,
    under: Option<TextEffectFrame>,
) {
    let layout = &placement.layout;
    let font = placement.font_size;
    // Keep the transition's offsets and clipping outside the scale under it.
    paint_text_effect_layered(context, layout, frame, under, font, || {
        placement.paint(context)
    });
}

/// Paint the active titles over the Rune editor's already composed still.
/// Use the same line positions, word runs and shadows as the motion compositor.
#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn paint_title_overlay(
    context: &Context,
    stage: MotionStage,
    composition: CompositionLayout,
    motion: &MotionState,
) {
    let time = motion.playhead;
    let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
    if let Some(group) = outside_text_layout_at(context, stage, motion, time, composition) {
        paint_outside_motion_text(context, card, stage, motion, time, &group);
    }
    for segment in &motion.text_segments {
        if segment.format.free_position {
            paint_free_motion_text(context, card, segment, time);
        }
    }
}

/// How far the card stands from its own place to clear the titles. A still in
/// the Rune editor draws its card layer moved by this much.
#[cfg(feature = "rune-image-editor")]
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(in crate::capture::editor) struct CardShift {
    pub x: f64,
    pub y: f64,
}

#[cfg(feature = "rune-image-editor")]
impl CardShift {
    pub fn lerp(self, to: Self, mix: f64) -> Self {
        Self {
            x: self.x + (to.x - self.x) * mix,
            y: self.y + (to.y - self.y) * mix,
        }
    }
}

/// Where the video's renderer moves the card at the playhead.
#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn title_card_shift(
    context: &Context,
    stage: MotionStage,
    composition: CompositionLayout,
    motion: &MotionState,
    pose: MotionTransform,
) -> CardShift {
    let time = motion.playhead;
    let group = outside_text_layout_at(context, stage, motion, time, composition);
    let card = outside_card_stage(
        context,
        stage,
        motion,
        time,
        composition,
        group.as_ref(),
        (pose, (0.5, 0.5)),
    );
    CardShift {
        x: card.center_x - stage.center_x,
        y: card.center_y - stage.center_y,
    }
}

/// A still's card with titles, placed as the video places it.
#[cfg(feature = "rune-image-editor")]
#[allow(clippy::too_many_arguments)]
pub(in crate::capture::editor) fn draw_titled_card(
    context: &Context,
    surface: &ImageSurface,
    composition: CompositionLayout,
    stage: MotionStage,
    transform: MotionTransform,
    appearance: &crate::recording::editor::model::MotionAppearance,
    motion: &MotionState,
    playing: bool,
) {
    let shift = title_card_shift(context, stage, composition, motion, transform);
    let radius = appearance.border_radius * f64::from(surface.width().max(surface.height())) / 400.0;
    let rounded = rounded_preview_texture(surface, radius);
    let _ = context.save();
    context.rectangle(
        stage.center_x - stage.bounds_w / 2.0,
        stage.center_y - stage.bounds_h / 2.0,
        stage.bounds_w,
        stage.bounds_h,
    );
    context.clip();
    context.translate(shift.x, shift.y);
    draw_transformed_card(
        context,
        rounded.as_ref().unwrap_or(surface),
        CardLayout::new(composition, stage, transform, (0.5, 0.5)),
        appearance,
        1.0,
        CARD_MESH_DIVISIONS,
        if playing {
            Filter::Bilinear
        } else {
            Filter::Good
        },
    );
    let _ = context.restore();
}

/// The title under the pointer, with the bounds of its outline.
#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn title_at(
    context: &Context,
    stage: MotionStage,
    composition: CompositionLayout,
    motion: &MotionState,
    pointer: (f64, f64),
) -> Option<(usize, [f64; 4])> {
    let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
    hovered_text(context, card, motion, motion.playhead, pointer)
}

/// The caret `cursor` bytes into a still's title, from its top to its foot.
#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn title_caret_line(
    context: &Context,
    stage: MotionStage,
    composition: CompositionLayout,
    motion: &MotionState,
    index: usize,
    cursor: usize,
) -> Option<((f64, f64), (f64, f64))> {
    let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
    text_caret_line(context, card, motion, motion.playhead, index, cursor)
}

#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn paint_title_caret(
    context: &Context,
    line: ((f64, f64), (f64, f64)),
) {
    draw_text_caret(context, line);
}

#[cfg(feature = "rune-image-editor")]
pub(in crate::capture::editor) fn paint_title_hover(context: &Context, bounds: [f64; 4]) {
    draw_text_hover(context, bounds);
    draw_text_drag_bar(context, bounds);
}

/// One pointer drag of a title between the stops around the card.
#[cfg(feature = "rune-image-editor")]
#[derive(Clone, Copy)]
pub(in crate::capture::editor) struct TitleDrag(TextDrag);

#[cfg(feature = "rune-image-editor")]
impl TitleDrag {
    pub fn begin(
        context: &Context,
        stage: MotionStage,
        composition: CompositionLayout,
        motion: &MotionState,
        origin: (f64, f64),
    ) -> Option<Self> {
        let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
        TextDrag::begin(context, card, motion, motion.playhead, origin).map(Self)
    }

    pub fn update(
        &mut self,
        context: &Context,
        stage: MotionStage,
        composition: CompositionLayout,
        motion: &MotionState,
        dx: f64,
        dy: f64,
    ) {
        let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
        self.0.update(context, card, motion, motion.playhead, dx, dy);
    }

    pub fn index(&self) -> usize {
        self.0.index
    }

    pub fn target(&self) -> (u8, u8) {
        self.0.target
    }

    /// The grabbed title at its stop, with the stops and the drop outline.
    pub fn paint(
        &self,
        context: &Context,
        stage: MotionStage,
        composition: CompositionLayout,
        motion: &MotionState,
    ) {
        let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
        self.0.draw(context, card, motion, motion.playhead);
    }
}

fn paint_outside_motion_text(
    context: &Context,
    card: CardLayout,
    _stage: MotionStage,
    motion: &MotionState,
    time: f64,
    group: &OutsideTextLayout,
) {
    for group in group.stacks() {
        let mut y = group.y;
        let mut lines = Vec::new();
        for (&index, &height) in group.indices.iter().zip(&group.heights) {
            let segment = &motion.text_segments[index];
            if let Some((placement, frame)) =
                outside_line(context, card, segment, time, group, y, height)
            {
                lines.push((segment, placement, frame));
            }
            y += height;
        }
        // The lines animate as one clip, so each needs to know the others.
        let frames: Vec<_> = {
            let clip: Vec<_> = lines
                .iter()
                .map(|(segment, placement, _)| ClipLine {
                    segment,
                    layout: &placement.layout,
                    to_stage: placement.to_stage,
                })
                .collect();
            lines
                .iter()
                .enumerate()
                .map(|(at, (segment, _, frame))| {
                    frame.map(|frame| {
                        let under = title_underlay(segment, frame, time)
                            .map(|under| share_clip_frame(under, at, &clip));
                        (share_clip_frame(frame, at, &clip), under)
                    })
                })
                .collect()
        };
        for ((_, mut placement, _), frames) in lines.into_iter().zip(frames) {
            if let Some((frame, under)) = frames {
                let _ = context.save();
                context.transform(placement.to_stage);
                placement.to_stage = Matrix::identity();
                paint_animated_title(context, &placement, frame, under);
                let _ = context.restore();
            } else {
                placement.paint(context);
            }
        }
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

#[cfg(test)]
mod title_fit_tests {
    use super::*;

    /// A clip of three "Title" lines after `edit`, laid out and placed the way
    /// the painter places it.
    fn placed(
        frame: (f64, f64),
        edit: impl Fn(&mut MotionState),
    ) -> (OutsideTextLayout, Vec<MotionTextPlacement>, f64) {
        let surface = ImageSurface::create(Format::ARgb32, 1, 1).unwrap();
        let context = Context::new(&surface).unwrap();
        let mut motion = MotionState::default();
        motion.add_text_at(0.0).unwrap();
        motion.add_text_line().unwrap();
        motion.add_text_line().unwrap();
        edit(&mut motion);
        let stage = MotionStage::output(frame.0, frame.1);
        let composition = motion_canvas(frame.0, frame.1, &motion.appearance, &motion.frame);
        let group = outside_text_layout_at(&context, stage, &motion, 0.5, composition).unwrap();
        let card = CardLayout::new(
            composition,
            group.card_stage,
            MotionTransform::default(),
            (0.5, 0.5),
        );
        let mut y = group.y;
        let mut lines = Vec::new();
        for (&index, &height) in group.indices.iter().zip(&group.heights) {
            let segment = &motion.text_segments[index];
            let (line, _) =
                outside_line(&context, card, segment, 0.5, &group, y, height).unwrap();
            lines.push(line);
            y += height;
        }
        (group, lines, stage.bounds_h * 0.06)
    }

    /// How much smaller than its font size a line is drawn.
    fn drawn_scale(line: &MotionTextPlacement) -> f64 {
        let (x, y) = line.to_stage.transform_distance(1.0, 0.0);
        x.hypot(y)
    }

    /// The text of each row the line was broken into.
    fn rows(line: &MotionTextPlacement) -> Vec<String> {
        let text = line.layout.text();
        (0..line.layout.line_count())
            .filter_map(|index| line.layout.line(index))
            .map(|row| {
                let start = row.start_index() as usize;
                text[start..start + row.length() as usize].to_string()
            })
            .collect()
    }

    #[test]
    fn a_widely_spaced_title_stays_on_one_row_at_its_own_size() {
        for frame in [(864.0, 648.0), (1920.0, 1080.0), (600.0, 900.0)] {
            for anchor in 0..4 {
                for spacing in [0.2, 0.5] {
                    let (group, lines, font) = placed(frame, |motion| {
                        for line in &mut motion.text_segments {
                            line.format.outside_anchor = anchor;
                        }
                        motion.text_segments[0].format.letter_spacing = spacing;
                    });
                    assert!((group.font_size - font).abs() < 1e-9);
                    for line in &lines {
                        let case = format!("{frame:?} anchor {anchor} spacing {spacing}");
                        assert_eq!(rows(line).len(), 1, "{case}: {:?}", rows(line));
                        assert!((line.font_size - font).abs() < 1e-6, "{case}");
                        assert!(
                            (drawn_scale(line) - 1.0).abs() < 1e-6,
                            "{case}: {}",
                            drawn_scale(line)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_automatic_column_grows_with_the_spacing() {
        let tight = placed((864.0, 648.0), |_| {}).0;
        let spaced = placed((864.0, 648.0), |motion| {
            motion.text_segments[0].format.letter_spacing = 0.5;
        })
        .0;
        assert!(spaced.text_width > tight.text_width + tight.font_size * 2.0);
    }

    #[test]
    fn a_word_wider_than_the_frame_shrinks_the_whole_clip_together() {
        let (group, lines, font) = placed((864.0, 648.0), |motion| {
            let first = &mut motion.text_segments[0];
            first.text = "Incomprehensibilities".into();
            first.size = 2.2;
            first.format.letter_spacing = 0.5;
        });
        assert!(group.font_size < font);
        for line in &lines {
            assert_eq!(rows(line).len(), 1, "{:?}", rows(line));
            assert!(drawn_scale(line) > 0.97, "{}", drawn_scale(line));
        }
        assert!((lines[0].font_size / lines[1].font_size - 2.2).abs() < 1e-6);
    }

    #[test]
    fn a_long_sentence_wraps_between_words_without_shrinking() {
        const SENTENCE: &str =
            "Stop checking your servers one by one and fix them all from a single place";
        for anchor in 0..4 {
            let (group, lines, font) = placed((864.0, 648.0), |motion| {
                for line in &mut motion.text_segments {
                    line.format.outside_anchor = anchor;
                }
                motion.text_segments[0].text = SENTENCE.into();
            });
            let rows = rows(&lines[0]);
            assert!(rows.len() > 1, "anchor {anchor}");
            let words: Vec<_> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
            let expected: Vec<_> = SENTENCE.split_whitespace().collect();
            assert_eq!(words, expected, "anchor {anchor}");
            assert!((group.font_size - font).abs() < 1e-9, "anchor {anchor}");
            for line in &lines {
                assert!((drawn_scale(line) - 1.0).abs() < 1e-6, "anchor {anchor}");
            }
        }
    }

    #[test]
    fn authored_line_breaks_are_the_only_breaks_of_a_short_title() {
        let (_, lines, _) = placed((864.0, 648.0), |motion| {
            let first = &mut motion.text_segments[0];
            first.text = "Wide open\nspaces".into();
            first.format.letter_spacing = 0.5;
        });
        let rows = rows(&lines[0]);
        let trimmed: Vec<_> = rows.iter().map(|row| row.trim_end()).collect();
        assert_eq!(trimmed, ["Wide open", "spaces"]);
    }

    /// Total coverage of "Title" painted in `format`.
    #[cfg(target_os = "linux")]
    fn ink(format: &MotionTextFormat) -> u64 {
        let mut surface = ImageSurface::create(Format::A8, 400, 140).unwrap();
        {
            let context = Context::new(&surface).unwrap();
            let layout = motion_text_layout(&context, format, "Title", 80.0, 0.0);
            pangocairo::functions::show_layout(&context, &layout);
        }
        let data = surface.data().unwrap();
        data.iter().map(|&alpha| u64::from(alpha)).sum()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn each_chosen_weight_changes_what_a_bold_title_paints() {
        let mut motion = MotionState::default();
        motion.add_text_at(0.0).unwrap();
        assert!(motion.text_segments[0].format.bold);
        let bold = ink(&motion.text_segments[0].format);
        let chosen = [300, 400, 500].map(|weight| {
            motion.set_selected_text_weight(weight);
            ink(&motion.text_segments[0].format)
        });
        assert!(chosen[0] < chosen[1] && chosen[1] < chosen[2], "{chosen:?}");
        assert!(chosen[2] < bold, "{chosen:?} {bold}");

        // A word's own weight is not overruled by the line's Bold.
        let mut format = motion.text_segments[0].format.clone();
        format.bold = true;
        format.word_styles = vec![Default::default()];
        format.word_styles[0].weight = Some(300);
        assert!(ink(&format) < bold);
    }
}
