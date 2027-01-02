use crate::recording::editor::model::{
    MotionTextAnimation as Effect, TextDirection, TextMovement, TextOrder, TextScale,
};

#[derive(Clone, Copy)]
struct TextEffectFrame {
    effect: Effect,
    movement: TextMovement,
    scope: MotionTextScope,
    phase: u8,
    elapsed: f64,
    duration: f64,
    strength: f64,
    /// The time over which staggered units take their turns.
    turns: f64,
    /// Where this line's units start among the units of its clip, and how
    /// many the clip has; both zero for a line on its own.
    first: usize,
    total: usize,
    /// The box every line of a Block clip moves about, in this line's
    /// layout coordinates.
    block: Option<[f64; 4]>,
}

impl TextEffectFrame {
    fn emphasis(line: &MotionTextSegment, time: f64) -> Option<Self> {
        let (elapsed, duration, strength) = line.emphasis_sample(time)?;
        let (start, end) = line.emphasis_window();
        Some(Self {
            effect: line.phase_effect(1),
            movement: line.format.movement[1],
            scope: line.phase_scope(1),
            phase: 1,
            elapsed,
            duration,
            strength,
            turns: duration.min(end - start),
            first: 0,
            total: 0,
            block: None,
        })
    }

    fn at(line: &MotionTextSegment, time: f64) -> Option<Self> {
        for phase in [2, 0, 1] {
            let effect = line.phase_effect(phase);
            let index = if phase == 2 && line.format.mirror_enter_exit {
                0
            } else {
                phase as usize
            };
            let movement = line.format.movement[index];
            if effect != Effect::None
                || movement.direction != TextDirection::None
                || movement.scale != TextScale::None
            {
                if phase == 1 {
                    return Self::emphasis(line, time);
                }
                let duration = line.transition_seconds(phase);
                let elapsed = if phase == 2 {
                    line.end - time
                } else {
                    time - line.start
                };
                if !(0.0..duration).contains(&elapsed) {
                    continue;
                }
                return Some(Self {
                    effect,
                    movement,
                    scope: line.phase_scope(phase),
                    phase,
                    elapsed,
                    duration,
                    strength: 1.0,
                    turns: duration,
                    first: 0,
                    total: 0,
                    block: None,
                });
            }
        }
        None
    }

    fn progress(self, rank: usize, count: usize) -> f64 {
        let steps = count.saturating_sub(1) as f64;
        let requested = f64::from(self.movement.stagger_ms) / 1000.0;
        let spread = if requested > 0.0 {
            (requested * steps).min(self.duration * 0.9)
        } else if steps == 0.0 || self.scope == MotionTextScope::Block {
            0.0
        } else {
            self.turns
                * match (self.phase, self.effect) {
                    // These already travel from unit to unit by rank.
                    (1, Effect::Wave | Effect::Twinkle) => 0.0,
                    (1, _) => 0.5,
                    (_, Effect::Typewriter | Effect::TypewriterOut) => steps / (steps + 1.0),
                    (
                        _,
                        Effect::Cascade
                        | Effect::CascadeOut
                        | Effect::LettersRise
                        | Effect::LettersSink,
                    ) => 0.75,
                    (_, Effect::Focus) => 0.65,
                    (_, Effect::Pop | Effect::PopOut) => 0.45,
                    (_, Effect::ScatterIn | Effect::ScatterOut) => 0.55,
                    _ => 0.5,
                }
        };
        let delay = rank as f64 * spread / steps.max(1.0);
        ((self.elapsed - delay) / (self.duration - spread).max(0.00001)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy)]
struct TextUnit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rank: usize,
}

// Shape once, then use the shaped positions for every frame. Grapheme
// boundaries keep combining marks and emoji together.
fn text_units(layout: &pango::Layout, frame: TextEffectFrame) -> Vec<TextUnit> {
    let text = layout.text();
    let mut units: Vec<TextUnit> = Vec::new();
    let mut boundary = true;
    for (byte, glyph) in text.grapheme_indices(true) {
        if glyph.trim().is_empty() {
            boundary = frame.scope == MotionTextScope::Word;
            continue;
        }
        let rect = layout.index_to_pos(byte as i32);
        let scale = f64::from(pango::SCALE);
        let x = f64::from(rect.x().min(rect.x() + rect.width())) / scale;
        let y = f64::from(rect.y()) / scale;
        let w = f64::from(rect.width().abs()) / scale;
        let h = f64::from(rect.height()) / scale;
        if let Some(last) = units.last_mut() {
            if !boundary && frame.scope != MotionTextScope::Character && (last.y - y).abs() < 0.5 {
                let right = (last.x + last.w).max(x + w);
                last.x = last.x.min(x);
                last.w = right - last.x;
                continue;
            }
        }
        units.push(TextUnit {
            x,
            y,
            w,
            h,
            rank: units.len(),
        });
        boundary = false;
    }
    let n = units.len();
    if frame.scope == MotionTextScope::Block || n > 512 {
        let shared = frame.block.filter(|_| frame.scope == MotionTextScope::Block);
        let [x, y, w, h] = shared.unwrap_or_else(|| {
            let (_, bounds) = layout.pixel_extents();
            [bounds.x(), bounds.y(), bounds.width(), bounds.height()].map(f64::from)
        });
        return vec![TextUnit {
            x,
            y,
            w,
            h,
            rank: 0,
        }];
    }
    // The order runs over the whole clip, not over each line of it.
    let total = frame.total.max(frame.first + n);
    let mut order: Vec<usize> = (0..total).collect();
    match frame.movement.order {
        TextOrder::Forward => {}
        TextOrder::Reverse => order.reverse(),
        TextOrder::Center => order.sort_by_key(|i| (2 * i + 1).abs_diff(total)),
        // A stable permutation avoids flicker between preview and export.
        TextOrder::Shuffle => {
            order.sort_by_key(|i| (*i as u32 + 1).wrapping_mul(2654435761).rotate_left(7))
        }
    }
    for (rank, index) in order.into_iter().enumerate() {
        if let Some(unit) = index
            .checked_sub(frame.first)
            .and_then(|i| units.get_mut(i))
        {
            unit.rank = rank;
        }
    }
    units
}

/// One line of a clip as the painter sees it.
struct ClipLine<'a> {
    segment: &'a MotionTextSegment,
    layout: &'a pango::Layout,
    to_stage: Matrix,
}

/// Places `frame`, made for line `at`, among the lines of its clip that move
/// the same way: letters, words and lines take turns down the whole title, and
/// a block moves as one.
fn share_clip_frame(
    mut frame: TextEffectFrame,
    at: usize,
    lines: &[ClipLine],
) -> TextEffectFrame {
    let base = frame;
    let effect = lines[at].segment.phase_effect(base.phase);
    let alike = |line: &ClipLine| {
        line.segment.phase_effect(base.phase) == effect
            && line.segment.phase_scope(base.phase) == base.scope
    };
    if base.scope == MotionTextScope::Block {
        let Ok(back) = lines[at].to_stage.try_invert() else {
            return frame;
        };
        let (mut left, mut top) = (f64::INFINITY, f64::INFINITY);
        let (mut right, mut bottom) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for line in lines.iter().filter(|line| alike(line)) {
            let (_, logical) = line.layout.pixel_extents();
            let to_own = motion_text_compose(&back, &line.to_stage);
            for x in [logical.x(), logical.x() + logical.width()] {
                for y in [logical.y(), logical.y() + logical.height()] {
                    let (x, y) = to_own.transform_point(x.into(), y.into());
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
        }
        if right > left && bottom > top {
            frame.block = Some([left, top, right - left, bottom - top]);
        }
    } else {
        for (index, line) in lines.iter().enumerate().filter(|(_, line)| alike(line)) {
            let count = text_units(line.layout, base).len();
            if index < at {
                frame.first += count;
            }
            frame.total += count;
        }
    }
    frame
}

/// The part of the title a unit paints. Where no other unit of the line lies
/// beyond it, it reaches further, so shadows, outlines and overhanging strokes
/// are not cut at the line's box.
fn unit_cell(units: &[TextUnit], index: usize, reach: f64) -> TextUnit {
    let mut cell = units[index];
    let row = |other: &TextUnit| (other.y - cell.y).abs() < 0.5;
    let left = !units.iter().any(|other| row(other) && other.x < cell.x);
    let right = !units.iter().any(|other| row(other) && other.x > cell.x);
    let above = !units.iter().any(|other| other.y < cell.y - 0.5);
    let below = !units.iter().any(|other| other.y > cell.y + 0.5);
    if left {
        cell.x -= reach;
        cell.w += reach;
    }
    if right {
        cell.w += reach;
    }
    if above {
        cell.y -= reach;
        cell.h += reach;
    }
    if below {
        cell.h += reach;
    }
    cell
}

/// A soft gaussian brightness wave travelling across the units of a text.
fn emphasis_glow(pos: f64, p: f64, start: f64, travel: f64, sigma: f64, count: usize) -> f64 {
    let center = start + p * travel;
    let d = if count > 1 {
        (pos - center) * (count - 1) as f64
    } else {
        (pos - center) * 13.0
    };
    (-0.5 * (d / sigma).powi(2)).exp()
}

fn back_out(p: f64) -> f64 {
    let c1 = 1.70158_f64;
    let c3 = c1 + 1.0;
    let t = p - 1.0;
    1.0 + c3 * t * t * t + c1 * t * t
}

/// Stable per-character starting offset, rotation and scale for Scatter.
fn scatter_motion(index: usize) -> (f64, f64, f64, f64) {
    let hash = |seed: f64| {
        let value = ((index as f64 + 1.0) * 12.9898 + seed * 78.233).sin() * 43758.5453;
        value - value.floor()
    };
    let angle = hash(0.0) * std::f64::consts::TAU;
    let distance = 0.9 + hash(1.0) * 1.1;
    let spin = (hash(2.0) - 0.5) * 0.7;
    let shrink = 0.25 + hash(3.0) * 0.25;
    (
        angle.cos() * distance,
        angle.sin() * distance,
        spin,
        shrink,
    )
}

fn reveal_opacity(pos: f64, amount: f64) -> f64 {
    let fade = 0.5;
    let edge = (1.0 - amount) + fade * (0.5 - amount);
    ((edge - pos) / fade + 0.5).clamp(0.0, 1.0)
}

#[derive(Clone, Copy)]
struct TextUnitMotion {
    opacity: f64,
    dx: f64,
    dy: f64,
    zoom: f64,
    rotate: f64,
    shimmer: bool,
    reveal: bool,
    blur: f64,
    p: f64,
    amount: f64,
}

fn text_unit_motion(
    frame: TextEffectFrame,
    unit: &TextUnit,
    index: usize,
    unit_count: usize,
    font: f64,
) -> Option<TextUnitMotion> {
    let p = frame.progress(unit.rank, unit_count);
    let emphasis = frame.phase == 1;
    let exit = frame.phase == 2;
    let amount = if emphasis {
        (p * std::f64::consts::PI).sin() * frame.strength
    } else {
        (1.0 - p).powi(2)
    };
    let rank_pos = if unit_count > 1 {
        f64::from(unit.rank as u32) / (unit_count - 1) as f64
    } else {
        0.5
    };
    let mut opacity = if emphasis { 1.0 } else { 1.0 - amount };
    let (mut dx, mut dy, mut zoom, mut rotate) = (0.0, 0.0, 1.0, 0.0);
    let mut shimmer = false;
    let mut reveal = false;
    if emphasis {
        match frame.effect {
            Effect::None => opacity = 1.0,
            Effect::Wave => {
                let phase = p * std::f64::consts::TAU - f64::from(unit.rank as u32) * 0.45;
                dy = 0.11 * amount * phase.sin();
            }
            Effect::Shimmer => {
                opacity = 1.0;
                shimmer = true;
            }
            Effect::Twinkle => {
                let bump = emphasis_glow(rank_pos, p, -0.25, 1.5, 4.0, unit_count);
                opacity = 1.0 - 0.30 * amount * bump;
            }
            Effect::Pulse => zoom = 1.0 + 0.05 * amount * amount,
            Effect::Grow => zoom = 1.0 + 0.125 * amount * amount,
            Effect::Shrink => zoom = 1.0 - 0.125 * amount * amount,
            Effect::Fade => opacity = 1.0 - 0.6 * amount,
            _ => {}
        }
    } else if exit {
        match frame.effect {
            Effect::None => opacity = 1.0,
            Effect::Typewriter | Effect::TypewriterOut => {
                opacity = if p > 0.0 { 1.0 } else { 0.0 };
            }
            Effect::Reveal => {
                opacity = 1.0;
                reveal = true;
            }
            Effect::Focus => {}
            Effect::Pop | Effect::PopOut => {
                let q = 1.0 - p;
                if q < 0.3 {
                    let t = q / 0.3;
                    zoom = 1.0 + 0.08 * t * t * (3.0 - 2.0 * t);
                } else {
                    let t = ((q - 0.3) / 0.7).clamp(0.0, 1.0);
                    zoom = 1.08 * (1.0 - t * t * t);
                }
            }
            Effect::Cascade | Effect::CascadeOut => dy = 1.4 * amount,
            Effect::ScatterIn | Effect::ScatterOut => {
                let (sx, sy, spin, shrink) = scatter_motion(index);
                dx = sx * amount;
                dy = sy * amount;
                rotate = spin * amount;
                zoom = (1.0 - shrink * amount).max(0.05);
            }
            Effect::FadeDown => dy = 0.45 * amount,
            Effect::FadeUp => dy = -0.45 * amount,
            Effect::SlideFromLeft => dx = 1.6 * amount,
            Effect::SlideFromRight => dx = -1.6 * amount,
            Effect::SlideTop | Effect::Sink => dy = 0.6 * amount,
            Effect::SlideBottom | Effect::Lift => dy = -0.6 * amount,
            Effect::ZoomIn | Effect::Shrink => zoom = (1.0 - 0.6 * amount).max(0.05),
            Effect::ZoomOut | Effect::Expand => zoom = 1.0 + 0.6 * amount,
            Effect::LettersRise | Effect::LettersSink => dy = amount,
            _ => {}
        }
    } else {
        match frame.effect {
            Effect::None => opacity = 1.0,
            Effect::Typewriter | Effect::TypewriterOut => {
                opacity = if p > 0.0 { 1.0 } else { 0.0 };
            }
            Effect::Reveal => {
                opacity = 1.0;
                reveal = true;
            }
            Effect::Focus => {}
            Effect::Pop | Effect::PopOut => zoom = back_out(p).max(0.0),
            Effect::Cascade | Effect::CascadeOut => dy = -1.4 * amount,
            Effect::ScatterIn | Effect::ScatterOut => {
                let (sx, sy, spin, shrink) = scatter_motion(index);
                dx = sx * amount;
                dy = sy * amount;
                rotate = spin * amount;
                zoom = (1.0 - shrink * amount).max(0.05);
            }
            Effect::FadeUp => dy = 0.45 * amount,
            Effect::FadeDown => dy = -0.45 * amount,
            Effect::SlideFromLeft => dx = -1.6 * amount,
            Effect::SlideFromRight => dx = 1.6 * amount,
            Effect::SlideTop => dy = -0.6 * amount,
            Effect::SlideBottom => dy = 0.6 * amount,
            Effect::ZoomIn | Effect::Shrink => zoom = (1.0 - 0.65 * amount).max(0.05),
            Effect::ZoomOut | Effect::Expand => zoom = 1.0 + 0.65 * amount,
            Effect::LettersRise | Effect::LettersSink => dy = amount,
            _ => {}
        }
    }
    let strength = amount * f64::from(frame.movement.strength.min(100)) / 100.0;
    zoom += match frame.movement.scale {
        TextScale::None => 0.0,
        TextScale::Up => -strength,
        TextScale::Down => strength,
    };
    match frame.movement.direction {
        TextDirection::None => {}
        TextDirection::Left => dx += strength,
        TextDirection::Right => dx -= strength,
        TextDirection::Up => dy += strength,
        TextDirection::Down => dy -= strength,
    }
    if opacity <= 0.0 || zoom <= 0.01 {
        return None;
    }
    let blur = if frame.effect == Effect::Focus && !emphasis {
        amount * font * 0.14
    } else {
        0.0
    };
    Some(TextUnitMotion {
        opacity,
        dx,
        dy,
        zoom,
        rotate,
        shimmer,
        reveal,
        blur,
        p,
        amount,
    })
}

fn apply_unit_motion(cr: &Context, unit: &TextUnit, motion: TextUnitMotion, font: f64) {
    let cx = unit.x + unit.w * 0.5;
    let cy = unit.y + unit.h * 0.5;
    cr.translate(cx + motion.dx * font, cy + motion.dy * font);
    if motion.rotate != 0.0 {
        cr.rotate(motion.rotate);
    }
    cr.scale(motion.zoom, motion.zoom);
    cr.translate(-cx, -cy);
}

fn transform_corner_point(
    origin: &TextUnit,
    motion: TextUnitMotion,
    font: f64,
    x: f64,
    y: f64,
) -> (f64, f64) {
    let cx = origin.x + origin.w * 0.5;
    let cy = origin.y + origin.h * 0.5;
    let mut px = (x - cx) * motion.zoom;
    let mut py = (y - cy) * motion.zoom;
    if motion.rotate != 0.0 {
        let (sin, cos) = motion.rotate.sin_cos();
        let rx = px * cos - py * sin;
        let ry = px * sin + py * cos;
        px = rx;
        py = ry;
    }
    (px + cx + motion.dx * font, py + cy + motion.dy * font)
}

fn transformed_unit_corners(
    origin: &TextUnit,
    unit: &TextUnit,
    motion: TextUnitMotion,
    font: f64,
) -> [(f64, f64); 4] {
    [
        transform_corner_point(origin, motion, font, unit.x, unit.y),
        transform_corner_point(origin, motion, font, unit.x + unit.w, unit.y),
        transform_corner_point(origin, motion, font, unit.x + unit.w, unit.y + unit.h),
        transform_corner_point(origin, motion, font, unit.x, unit.y + unit.h),
    ]
}

fn under_unit_index(outer: &TextUnit, units: &[TextUnit]) -> Option<usize> {
    if units.is_empty() {
        return None;
    }
    if units.len() == 1 {
        return Some(0);
    }
    let overlap = |unit: &TextUnit| {
        let width = (outer.x + outer.w).min(unit.x + unit.w) - outer.x.max(unit.x);
        let height = (outer.y + outer.h).min(unit.y + unit.h) - outer.y.max(unit.y);
        width.max(0.0) * height.max(0.0)
    };
    units
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| overlap(left).total_cmp(&overlap(right)))
        .filter(|(_, unit)| overlap(unit) > 0.0)
        .map(|(index, _)| index)
}

fn paint_text_effect(
    cr: &Context,
    layout: &pango::Layout,
    frame: TextEffectFrame,
    font: f64,
    paint: impl Fn(),
) {
    paint_text_effect_layered(cr, layout, frame, None, font, paint);
}

fn paint_text_effect_layered(
    cr: &Context,
    layout: &pango::Layout,
    frame: TextEffectFrame,
    under: Option<TextEffectFrame>,
    font: f64,
    paint: impl Fn(),
) {
    let units = text_units(layout, frame);
    let unit_count = frame.total.max(units.len());
    let reach = font * 0.3;
    let base_pattern = {
        let _ = cr.save();
        let (_, bounds) = layout.pixel_extents();
        let margin = 2.5 * font;
        cr.rectangle(
            f64::from(bounds.x()) - margin,
            f64::from(bounds.y()) - margin,
            f64::from(bounds.width()) + 2.0 * margin,
            f64::from(bounds.height()) + 2.0 * margin,
        );
        cr.clip();
        cr.push_group();
        paint();
        let pattern = cr.pop_group();
        let _ = cr.restore();
        match pattern {
            Ok(pattern) => pattern,
            Err(_) => return,
        }
    };
    // Grow and Shrink scale the title underneath a transition. Build that
    // scaled source once, then clip each transition unit to its transformed
    // bounds so the outer transition never crops strokes the scaling moved.
    let (pattern, under_units) = if let Some(under_frame) = under {
        let under_units = text_units(layout, under_frame);
        let under_count = under_frame.total.max(under_units.len());
        let under_motions: Vec<_> = under_units
            .iter()
            .enumerate()
            .map(|(index, unit)| {
                text_unit_motion(under_frame, unit, under_frame.first + index, under_count, font)
            })
            .collect();
        let _ = cr.save();
        cr.push_group();
        for (index, unit) in under_units.iter().enumerate() {
            let Some(motion) = under_motions[index] else {
                continue;
            };
            let _ = cr.save();
            apply_unit_motion(cr, unit, motion, font);
            if under_units.len() > 1 {
                let cell = unit_cell(&under_units, index, reach);
                cr.rectangle(cell.x, cell.y, cell.w, cell.h);
                cr.clip();
            }
            let _ = cr.set_source(&base_pattern);
            let _ = cr.paint();
            let _ = cr.restore();
        }
        let grouped = cr.pop_group();
        let _ = cr.restore();
        let Ok(pattern) = grouped else { return };
        (pattern, Some((under_units, under_motions)))
    } else {
        (base_pattern, None)
    };
    for (index, unit) in units.iter().enumerate() {
        let Some(motion) = text_unit_motion(frame, unit, frame.first + index, unit_count, font)
        else {
            continue;
        };
        let _ = cr.save();
        apply_unit_motion(cr, unit, motion, font);
        let mut gradient_span = (unit.x, unit.x + unit.w.max(1.0));
        if units.len() > 1 {
            let cell = unit_cell(&units, index, reach);
            let mut clipped = false;
            if let Some((under_units, under_motions)) = &under_units {
                if let Some(under_index) = under_unit_index(unit, under_units) {
                    if let Some(under_motion) = under_motions[under_index] {
                        let corners = transformed_unit_corners(
                            &under_units[under_index],
                            &cell,
                            under_motion,
                            font,
                        );
                        path_through_points(cr, &corners);
                        cr.clip();
                        let min_x = corners
                            .iter()
                            .map(|point| point.0)
                            .fold(f64::INFINITY, f64::min);
                        let max_x = corners
                            .iter()
                            .map(|point| point.0)
                            .fold(f64::NEG_INFINITY, f64::max);
                        gradient_span = (min_x, max_x.max(min_x + 1.0));
                        clipped = true;
                    }
                }
            }
            if !clipped {
                cr.rectangle(cell.x, cell.y, cell.w, cell.h);
                cr.clip();
            }
        }
        if motion.shimmer || motion.reveal {
            let (x0, x1) = gradient_span;
            let gradient = cairo::LinearGradient::new(x0, 0.0, x1, 0.0);
            const STEPS: usize = 24;
            for step in 0..=STEPS {
                let t = step as f64 / STEPS as f64;
                let x = x0 + (x1 - x0) * t;
                let alpha = if motion.shimmer {
                    let center = x0 + (x1 - x0) * (-0.25 + 1.5 * motion.p);
                    let band = ((x1 - x0) * 0.28).max(font * 1.5);
                    let d = ((x - center) / band).abs();
                    let bump = if d >= 1.0 {
                        0.0
                    } else {
                        0.5 * (1.0 + (std::f64::consts::PI * d).cos())
                    };
                    1.0 - 0.42 * motion.amount * (1.0 - bump)
                } else {
                    let norm = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                    reveal_opacity(norm, motion.amount)
                };
                gradient.add_color_stop_rgba(t, 1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0));
            }
            let _ = cr.set_source(&pattern);
            let _ = cr.mask(&gradient);
        } else if motion.blur > 0.2 {
            const KERNEL: [(f64, f64, f64); 13] = [
                (0.0, 0.0, 0.32),
                (-1.0, 0.0, 0.10),
                (1.0, 0.0, 0.10),
                (0.0, -1.0, 0.10),
                (0.0, 1.0, 0.10),
                (-0.7, -0.7, 0.055),
                (0.7, -0.7, 0.055),
                (-0.7, 0.7, 0.055),
                (0.7, 0.7, 0.055),
                (-1.8, 0.0, 0.015),
                (1.8, 0.0, 0.015),
                (0.0, -1.8, 0.015),
                (0.0, 1.8, 0.015),
            ];
            for (ox, oy, weight) in KERNEL {
                let _ = cr.save();
                cr.translate(ox * motion.blur, oy * motion.blur);
                let _ = cr.set_source(&pattern);
                let _ = cr.paint_with_alpha(motion.opacity * weight);
                let _ = cr.restore();
            }
        } else {
            let _ = cr.set_source(&pattern);
            let _ = cr.paint_with_alpha(motion.opacity);
        }
        let _ = cr.restore();
    }
}

pub(in crate::capture::editor) fn paint_text_tile(
    cr: &Context,
    width: i32,
    height: i32,
    lines: &[MotionTextSegment],
    sample: Option<(Effect, u8, f64)>,
    color: gtk4::gdk::RGBA,
) {
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    let mut total = 0.0;
    let mut widest = width;
    let mut layouts = Vec::new();
    for line in lines {
        let font = 26.0 * line.size;
        let layout = motion_text_layout(cr, &line.format, motion_text_content(line), font, 0.0);
        let (w, h) = layout.pixel_size();
        widest = widest.max(f64::from(w));
        total += f64::from(h);
        layouts.push((line, layout, font, w, h));
    }
    let scale = (height / total.max(1.0)).min(width / widest).min(1.0);
    let _ = cr.save();
    cr.translate(width * 0.5, (height - total * scale) * 0.5);
    cr.scale(scale, scale);
    cr.set_source_rgb(
        color.red().into(),
        color.green().into(),
        color.blue().into(),
    );
    let mut top = 0.0;
    let clip: Vec<_> = layouts
        .iter()
        .map(|(line, layout, _, w, h)| {
            let placed = ClipLine {
                segment: line,
                layout,
                to_stage: Matrix::new(1.0, 0.0, 0.0, 1.0, -f64::from(*w) * 0.5, top),
            };
            top += f64::from(*h);
            placed
        })
        .collect();
    for (at, (line, layout, font, w, h)) in layouts.iter().enumerate() {
        let _ = cr.save();
        cr.translate(-f64::from(*w) * 0.5, 0.0);
        let paint = || {
            cr.move_to(0.0, 0.0);
            pangocairo::functions::show_layout(cr, layout);
        };
        if let Some((effect, phase, elapsed)) = sample {
            let duration = line.phase_duration(phase).max(0.05);
            let index = if phase == 2 && line.format.mirror_enter_exit {
                0
            } else {
                phase as usize
            };
            let elapsed = match phase {
                1 => elapsed % duration,
                2 => {
                    // Play the exit as soon as the tile is hovered, then hold
                    // the title at rest before looping.
                    let cycle = elapsed % (duration + 0.45);
                    if cycle < duration {
                        duration - cycle
                    } else {
                        duration
                    }
                }
                _ => (elapsed % (duration + 0.5)).min(duration),
            };
            let frame = TextEffectFrame {
                effect,
                phase,
                scope: line.phase_scope(phase),
                movement: line.format.movement[index],
                duration,
                elapsed,
                // In the small gallery tile a short title can sit almost
                // entirely inside the band. Increase the contrast of the
                // sweep here only, leaving the composition unchanged.
                strength: if effect == Effect::Shimmer { 1.8 } else { 1.0 },
                turns: duration,
                first: 0,
                total: 0,
                block: None,
            };
            let frame = share_clip_frame(frame, at, &clip);
            paint_text_effect(cr, layout, frame, *font, paint);
        } else {
            paint();
        }
        let _ = cr.restore();
        cr.translate(0.0, f64::from(*h));
    }
    let _ = cr.restore();
}
