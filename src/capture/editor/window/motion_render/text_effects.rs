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
}

impl TextEffectFrame {
    fn at(line: &MotionTextSegment, time: f64) -> Option<Self> {
        for phase in [2, 0, 1] {
            let duration = line.phase_duration(phase);
            let elapsed = match phase {
                2 => line.end - time,
                1 => time - (line.start + line.end - duration) * 0.5,
                _ => time - line.start,
            };
            if duration <= 0.0 || !(0.0..duration).contains(&elapsed) {
                continue;
            }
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
                return Some(Self {
                    effect,
                    movement,
                    scope: line.scope,
                    phase,
                    elapsed,
                    duration,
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
            self.duration
                * match self.effect {
                    Effect::Typewriter | Effect::TypewriterOut => steps / (steps + 1.0),
                    Effect::Cascade
                    | Effect::CascadeOut
                    | Effect::LettersRise
                    | Effect::LettersSink => 0.75,
                    Effect::Focus if self.phase == 2 => 0.65,
                    _ => 0.0,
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
        let (w, h) = layout.pixel_size();
        return vec![TextUnit {
            x: 0.0,
            y: 0.0,
            w: w.into(),
            h: h.into(),
            rank: 0,
        }];
    }
    let mut order: Vec<usize> = (0..n).collect();
    match frame.movement.order {
        TextOrder::Forward => {}
        TextOrder::Reverse => order.reverse(),
        TextOrder::Center => order.sort_by_key(|i| (2 * i + 1).abs_diff(n)),
        // A stable permutation avoids flicker between preview and export.
        TextOrder::Shuffle => {
            order.sort_by_key(|i| (*i as u32 + 1).wrapping_mul(2654435761).rotate_left(7))
        }
    }
    for (rank, index) in order.into_iter().enumerate() {
        units[index].rank = rank;
    }
    units
}

/// A raised-cosine pulse travelling across the units of a text, in letter
/// widths. With a single unit the pulse passes through its centre instead.
fn emphasis_pulse(pos: f64, p: f64, start: f64, travel: f64, half_width: f64, count: usize) -> f64 {
    let center = start + p * travel;
    let d = if count > 1 {
        (pos - center) * (count - 1) as f64
    } else {
        (pos - center) * 13.0
    };
    if d.abs() >= half_width {
        0.0
    } else {
        0.5 * (1.0 + (std::f64::consts::PI * d / half_width).cos())
    }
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

fn paint_text_effect(
    cr: &Context,
    layout: &pango::Layout,
    frame: TextEffectFrame,
    font: f64,
    paint: impl Fn(),
) {
    let units = text_units(layout, frame);
    let min_x = units.iter().map(|u| u.x).fold(f64::INFINITY, f64::min);
    let max_x = units
        .iter()
        .map(|u| u.x + u.w)
        .fold(f64::NEG_INFINITY, f64::max);
    let text_width = (max_x - min_x).max(1.0);
    let min_y = units.iter().map(|u| u.y).fold(f64::INFINITY, f64::min);
    let max_y = units
        .iter()
        .map(|u| u.y + u.h)
        .fold(f64::NEG_INFINITY, f64::max);
    let block_cx = min_x + text_width * 0.5;
    let block_cy = (min_y + max_y) * 0.5;
    let unit_count = units.len();
    let _ = cr.save();
    let (width, height) = layout.pixel_size();
    cr.rectangle(
        -font,
        -font,
        f64::from(width) + 2.0 * font,
        f64::from(height) + 2.0 * font,
    );
    cr.clip();
    cr.push_group();
    paint();
    let pattern = cr.pop_group();
    let _ = cr.restore();
    let Ok(pattern) = pattern else { return };
    for (i, unit) in units.iter().enumerate() {
        let p = frame.progress(unit.rank, units.len());
        let emphasis = frame.phase == 1;
        let exit = frame.phase == 2;
        let amount = if emphasis {
            (p * std::f64::consts::PI).sin()
        } else {
            (1.0 - p).powi(2)
        };
        let pos = (unit.x + unit.w * 0.5 - min_x) / text_width;
        let rank_pos = if unit_count > 1 {
            f64::from(unit.rank as u32) / (unit_count - 1) as f64
        } else {
            0.5
        };
        let mut opacity = if emphasis { 1.0 } else { 1.0 - amount };
        let (mut dx, mut dy, mut zoom) = (0.0, 0.0, 1.0);
        let mut wipe = 1.0;
        let mut block_scale = false;
        if emphasis {
            match frame.effect {
                Effect::None => opacity = 1.0,
                Effect::Wave => {
                    let phase = p * std::f64::consts::TAU - f64::from(unit.rank as u32) * 0.45;
                    dy = 0.12 * phase.sin();
                }
                Effect::Shimmer => {
                    let bump = emphasis_pulse(rank_pos, p, -0.35, 1.7, 3.5, unit_count);
                    opacity = 0.58 + 0.42 * bump;
                }
                Effect::Twinkle => {
                    let bump = emphasis_glow(rank_pos, p, -0.35, 1.7, 2.4, unit_count);
                    opacity = 0.73 + 0.27 * bump;
                }
                Effect::Pulse => {
                    zoom = 1.0 + 0.05 * (1.0 - (1.0 - p).powi(3));
                    block_scale = true;
                }
                Effect::Grow => {
                    zoom = 1.0 + 0.125 * p;
                    block_scale = true;
                }
                Effect::Shrink => {
                    zoom = 1.0 - 0.125 * p;
                    block_scale = true;
                }
                Effect::Fade => opacity = 1.0 - 0.6 * amount,
                Effect::Pop => zoom += 0.25 * amount,
                Effect::Cascade => dy = -1.8 * amount,
                Effect::ScatterIn => {
                    let angle = i as f64 * 2.4 + 0.7;
                    dx = angle.cos() * amount * 1.6;
                    dy = angle.sin() * amount * 1.6;
                    zoom -= 0.45 * amount;
                }
                Effect::Reveal => {
                    wipe = 1.0 - amount;
                    opacity = 1.0;
                }
                Effect::FadeUp => dy = 0.55 * amount,
                Effect::FadeDown => dy = -0.55 * amount,
                Effect::SlideFromLeft => dx = -1.6 * amount,
                Effect::SlideFromRight => dx = 1.6 * amount,
                Effect::SlideTop | Effect::Sink => dy = -amount,
                Effect::SlideBottom | Effect::Lift => dy = amount,
                Effect::ZoomIn => zoom -= 0.65 * amount,
                Effect::ZoomOut | Effect::Expand => zoom += 0.65 * amount,
                Effect::LettersRise | Effect::LettersSink => {
                    dy = amount;
                    zoom -= 0.25 * amount;
                }
                Effect::Typewriter | Effect::TypewriterOut => opacity = 1.0 - amount,
                Effect::Focus | Effect::PopOut | Effect::CascadeOut | Effect::ScatterOut => {}
            }
        } else if exit {
            match frame.effect {
                Effect::None => opacity = 1.0,
                Effect::Fade => {}
                Effect::Typewriter | Effect::TypewriterOut => {
                    opacity = if p > 0.0 { 1.0 } else { 0.0 };
                }
                Effect::Reveal => {
                    let fade = 0.55;
                    let edge = (1.0 - amount) * (1.0 + fade);
                    opacity = ((edge - pos) / fade).clamp(0.0, 1.0);
                }
                Effect::Focus => {}
                Effect::Pop | Effect::PopOut => {
                    zoom += -0.7 * amount + 0.24 * (p * std::f64::consts::PI).sin();
                    block_scale = true;
                }
                Effect::Cascade | Effect::CascadeOut => dy = 1.8 * amount,
                Effect::ScatterIn | Effect::ScatterOut => {
                    let angle = i as f64 * 2.4 + 0.7;
                    dx = angle.cos() * amount * 1.6;
                    dy = angle.sin() * amount * 1.6;
                    zoom -= 0.45 * amount;
                }
                Effect::FadeDown => dy = 0.55 * amount,
                Effect::FadeUp => dy = -0.55 * amount,
                Effect::SlideFromLeft => dx = 1.6 * amount,
                Effect::SlideFromRight => dx = -1.6 * amount,
                Effect::SlideTop | Effect::Sink => dy = amount,
                Effect::SlideBottom | Effect::Lift => dy = -amount,
                Effect::ZoomIn | Effect::Shrink => {
                    zoom -= 0.6 * amount;
                    block_scale = true;
                }
                Effect::ZoomOut | Effect::Expand => {
                    zoom += 0.6 * amount;
                    block_scale = true;
                }
                Effect::LettersRise | Effect::LettersSink => {
                    dy = amount;
                    zoom -= 0.25 * amount;
                }
                Effect::Wave | Effect::Shimmer | Effect::Twinkle | Effect::Pulse | Effect::Grow => {
                }
            }
        } else {
            match frame.effect {
                Effect::None => opacity = 1.0,
                Effect::Typewriter | Effect::TypewriterOut => {
                    opacity = if p > 0.0 { 1.0 } else { 0.0 };
                }
                Effect::Fade | Effect::Focus => {}
                Effect::Pop | Effect::PopOut => {
                    zoom += -0.7 * amount + 0.24 * (p * std::f64::consts::PI).sin();
                }
                Effect::Cascade | Effect::CascadeOut => dy = -1.8 * amount,
                Effect::ScatterIn | Effect::ScatterOut => {
                    let angle = i as f64 * 2.4 + 0.7;
                    dx = angle.cos() * amount * 1.6;
                    dy = angle.sin() * amount * 1.6;
                    zoom -= 0.45 * amount;
                }
                Effect::Reveal => {
                    wipe = 1.0 - amount;
                    opacity = 1.0;
                }
                Effect::FadeUp => dy = 0.55 * amount,
                Effect::FadeDown => dy = -0.55 * amount,
                Effect::SlideFromLeft => dx = -1.6 * amount,
                Effect::SlideFromRight => dx = 1.6 * amount,
                Effect::SlideTop => dy = -amount,
                Effect::SlideBottom => dy = amount,
                Effect::ZoomIn | Effect::Shrink => zoom -= 0.65 * amount,
                Effect::ZoomOut | Effect::Expand => zoom += 0.65 * amount,
                Effect::LettersRise | Effect::LettersSink => {
                    dy = amount;
                    zoom -= 0.25 * amount;
                }
                Effect::Sink | Effect::Lift => {}
                Effect::Wave | Effect::Shimmer | Effect::Twinkle | Effect::Pulse | Effect::Grow => {
                }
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
        if opacity <= 0.0 {
            continue;
        }
        let _ = cr.save();
        let (cx, cy) = if block_scale {
            (block_cx, block_cy)
        } else {
            (unit.x + unit.w * 0.5, unit.y + unit.h * 0.5)
        };
        cr.translate(cx + dx * font, cy + dy * font);
        cr.scale(zoom.max(0.01), zoom.max(0.01));
        cr.translate(-cx, -cy);
        if units.len() > 1 || wipe < 1.0 {
            cr.rectangle(unit.x, unit.y, unit.w * wipe, unit.h);
            cr.clip();
        }
        if frame.effect == Effect::Focus && amount > 0.015 {
            let spread = if exit { 0.09 } else { 0.05 };
            for step in 0..12 {
                let angle = f64::from(step) * 2.4;
                let radius = font * amount * spread * f64::from(step).sqrt();
                let _ = cr.save();
                cr.translate(radius * angle.cos(), radius * angle.sin());
                let _ = cr.set_source(&pattern);
                let _ = cr.paint_with_alpha(opacity / 8.0);
                let _ = cr.restore();
            }
        } else {
            let _ = cr.set_source(&pattern);
            let _ = cr.paint_with_alpha(opacity);
        }
        let _ = cr.restore();
    }
}

pub(super) fn paint_text_tile(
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
    for (line, layout, font, w, h) in layouts {
        let _ = cr.save();
        cr.translate(-f64::from(w) * 0.5, 0.0);
        let paint = || {
            cr.move_to(0.0, 0.0);
            pangocairo::functions::show_layout(cr, &layout);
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
                    // Hold the title at rest briefly, then play the exit.
                    let cycle = elapsed % (duration + 0.5);
                    if cycle < 0.5 {
                        duration
                    } else {
                        duration - (cycle - 0.5)
                    }
                }
                _ => (elapsed % (duration + 0.5)).min(duration),
            };
            let frame = TextEffectFrame {
                effect,
                phase,
                scope: line.scope,
                movement: line.format.movement[index],
                duration,
                elapsed,
            };
            paint_text_effect(cr, &layout, frame, font, paint);
        } else {
            paint();
        }
        let _ = cr.restore();
        cr.translate(0.0, f64::from(h));
    }
    let _ = cr.restore();
}
