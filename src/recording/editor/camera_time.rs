//! Composition-to-footage time mapping and the studied screen spring used by
//! the webcam layouts and the split's resting edge.

use super::model::{CameraSpring, VideoEditState, ZoomClip};

/// The studied screen spring's precision setting.
pub(super) const SCREEN_SPRING_PRECISION: f64 = 0.002;

/// How composition time maps onto recorded source time.
///
/// Each entry is `(composition_start, composition_end, source_start, source_end)`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TimeMapping {
    segments: Vec<(f64, f64, f64, f64)>,
}

impl Default for TimeMapping {
    fn default() -> Self {
        Self {
            segments: vec![(0.0, f64::INFINITY, 0.0, f64::INFINITY)],
        }
    }
}

impl TimeMapping {
    pub(super) fn new(segments: Vec<(f64, f64, f64, f64)>) -> Self {
        Self {
            segments: segments
                .into_iter()
                .filter(|&(comp_start, comp_end, source_start, source_end)| {
                    comp_start.is_finite()
                        && comp_end.is_finite()
                        && source_start.is_finite()
                        && source_end.is_finite()
                        && comp_end > comp_start
                        && source_end >= source_start
                })
                .collect(),
        }
    }

    /// Build the mapping from the editor's placed segments.
    pub(super) fn from_state(state: &VideoEditState) -> Self {
        let slots = state.placed_segment_slots();
        if slots.is_empty() {
            return Self::default();
        }
        let segments = slots
            .into_iter()
            .map(|(index, composition_start, source_start, source_end)| {
                let duration = state.segment_timeline_duration(index);
                (
                    composition_start,
                    composition_start + duration,
                    source_start,
                    source_end,
                )
            })
            .collect();
        Self::new(segments)
    }

    /// The recorded source time shown at `composition` seconds, or `None`
    /// between segments and past the end.
    pub(super) fn source_at(&self, composition: f64) -> Option<f64> {
        if !composition.is_finite() {
            return None;
        }
        self.segments
            .iter()
            .find(|&&(start, end, _, _)| composition >= start && composition < end)
            .map(|&(start, end, source_start, source_end)| {
                let rate = segment_rate(start, end, source_start, source_end);
                (source_start + (composition - start) * rate).min(source_end)
            })
    }

    /// Every `(composition_start, composition_end, source_start, source_end)`
    /// footage window a clip's span covers. The identity mapping yields the
    /// clip itself.
    pub(super) fn windows(&self, clip: &ZoomClip) -> Vec<(f64, f64, f64, f64)> {
        self.segments
            .iter()
            .filter_map(|&(comp_start, comp_end, source_start, source_end)| {
                let start = clip.start.max(comp_start);
                let end = clip.end.min(comp_end);
                if end <= start {
                    return None;
                }
                let rate = segment_rate(comp_start, comp_end, source_start, source_end);
                let source_start = source_start + (start - comp_start) * rate;
                let source_end = (source_start + (end - start) * rate).min(source_end);
                Some((start, end, source_start, source_end))
            })
            .collect()
    }
}

fn segment_rate(comp_start: f64, comp_end: f64, source_start: f64, source_end: f64) -> f64 {
    let rate = (source_end - source_start) / (comp_end - comp_start);
    if rate.is_finite() {
        rate.max(0.0)
    } else {
        1.0
    }
}

/// The rest tolerance the studied spring sets whenever its target changes:
/// the move's size times the precision setting, never under one move unit.
pub(super) fn studied_precision(value: f64, target: f64, precision: f64) -> f64 {
    if value == target {
        return 1.0;
    }
    (value - target).abs().max(1.0) * precision
}

/// One studied spring advance: the overspeed damping is chosen once per call,
/// then the spring integrates in whole milliseconds.
pub(super) fn studied_advance(
    mut value: f64,
    mut velocity: f64,
    target: f64,
    spring: CameraSpring,
    precision: f64,
    millis: f64,
) -> (f64, f64) {
    if millis.is_nan()
        || millis <= 0.0
        || !value.is_finite()
        || !velocity.is_finite()
        || !target.is_finite()
    {
        return (value, velocity);
    }
    let stiffness = spring.stiffness.max(f64::EPSILON);
    let mass = spring.mass.max(f64::EPSILON);
    let mut damping = spring.damping.max(0.0);
    let displacement = target - value;
    if velocity * displacement > 0.0 {
        let natural = (stiffness / mass).sqrt();
        if velocity.abs() > displacement.abs() * natural {
            damping = damping.max(2.0 * (mass * stiffness).sqrt());
        }
    }
    let steps = millis.ceil() as u64;
    for step in 1..=steps {
        let step = step as f64;
        let dt = if step > millis {
            (step - millis) / 1000.0
        } else {
            0.001
        };
        let acceleration = (-(value - target) * stiffness - velocity * damping) / mass;
        let next_velocity = velocity + acceleration * dt;
        let next_value = value + next_velocity * dt;
        if next_velocity.abs() < precision && (next_value - target).abs() < precision {
            return (target, 0.0);
        }
        velocity = next_velocity;
        value = next_value;
    }
    (value, velocity)
}
