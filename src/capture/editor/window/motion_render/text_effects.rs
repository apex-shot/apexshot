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
                    Effect::Typewriter => steps / (steps + 1.0),
                    Effect::Cascade | Effect::LettersRise => 0.75,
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

fn paint_text_effect(
    cr: &Context,
    layout: &pango::Layout,
    frame: TextEffectFrame,
    font: f64,
    paint: impl Fn(),
) {
    let units = text_units(layout, frame);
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
        let amount = if emphasis {
            (p * std::f64::consts::PI).sin()
        } else {
            (1.0 - p).powi(2)
        };
        let mut opacity = if emphasis { 1.0 } else { 1.0 - amount };
        let (mut dx, mut dy, mut zoom) = (0.0, 0.0, 1.0);
        let mut wipe = 1.0;
        match frame.effect {
            Effect::None => opacity = 1.0,
            Effect::Typewriter => {
                opacity = if emphasis {
                    1.0 - amount
                } else if p > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Effect::Fade => {
                if emphasis {
                    opacity = 1.0 - 0.6 * amount;
                }
            }
            Effect::Focus => {}
            Effect::Pop => {
                zoom += if emphasis {
                    0.25 * amount
                } else {
                    -0.7 * amount + 0.24 * (p * std::f64::consts::PI).sin()
                }
            }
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
            Effect::SlideTop => dy = -amount,
            Effect::SlideBottom => dy = amount,
            Effect::ZoomIn => zoom -= 0.65 * amount,
            Effect::ZoomOut => zoom += 0.65 * amount,
            Effect::LettersRise => {
                dy = amount;
                zoom -= 0.25 * amount;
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
        let cx = unit.x + unit.w * 0.5;
        let cy = unit.y + unit.h * 0.5;
        cr.translate(cx + dx * font, cy + dy * font);
        cr.scale(zoom.max(0.01), zoom.max(0.01));
        cr.translate(-cx, -cy);
        if units.len() > 1 || wipe < 1.0 {
            cr.rectangle(unit.x, unit.y, unit.w * wipe, unit.h);
            cr.clip();
        }
        if frame.effect == Effect::Focus && amount > 0.015 {
            for step in 0..12 {
                let angle = f64::from(step) * 2.4;
                let radius = font * amount * 0.05 * f64::from(step).sqrt();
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
            let time = (elapsed % (duration + 0.5)).min(duration);
            let index = if phase == 2 && line.format.mirror_enter_exit {
                0
            } else {
                phase as usize
            };
            let frame = TextEffectFrame {
                effect,
                phase,
                scope: line.scope,
                movement: line.format.movement[index],
                duration,
                elapsed: if phase == 2 { duration - time } else { time },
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
