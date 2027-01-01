//! The Redact lane while a scan runs. A head crosses the footage as the
//! detectors work, masks appear behind it as they are found, and the studied
//! band of light passes over the lane until the finished masks fade in.
use super::{
    redact,
    theme::Theme,
    transport::{tone, CLIP},
    Clip,
};
use crate::recording::editor::redaction::{
    group_redaction_ranges, RedactionKind, ScanHit, ScanTargets,
};
use rune::{el, El, ElementShader, ShaderSpec};
use std::time::{Duration, Instant};

/// Hits closer than this belong to the same stretch.
const JOIN_SECONDS: f64 = 0.6;
/// How quickly the head catches up with the scan's progress.
const HEAD_EASE_SECONDS: f64 = 0.35;
/// How long the finished masks take to fade in.
const SETTLE: Duration = Duration::from_millis(280);

const SWEEP: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let c = rune_sample(in.uv);
    let at = fract(u_rune.time / 1.3) * 1.5 - 0.25;
    let d = (in.uv.x - at) / 0.11;
    let glow = exp(-d * d) * 0.32;
    return vec4<f32>(mix(c.rgb, vec3<f32>(c.a), glow), c.a);
}
"#;

/// What a running scan has found so far, and how far its head has come.
pub(super) struct Live {
    /// Stretches of source seconds, merged per detector.
    spans: Vec<(RedactionKind, f64, f64)>,
    head: f64,
    ticked: Instant,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            spans: Vec::new(),
            head: 0.0,
            ticked: Instant::now(),
        }
    }
}

impl Live {
    pub(super) fn add(&mut self, hit: &ScanHit) {
        // Half the sampling interval of the detector that reported it.
        let lead = match hit.kind {
            RedactionKind::Text => 0.5,
            RedactionKind::Face => 0.125,
            RedactionKind::Manual => return,
        };
        let (start, end) = (hit.time, hit.time + lead);
        let joined = self.spans.iter_mut().rev().find(|(kind, from, to)| {
            *kind == hit.kind && start <= *to + JOIN_SECONDS && end >= *from - JOIN_SECONDS
        });
        match joined {
            Some((_, from, to)) => {
                *from = from.min(start);
                *to = to.max(end);
            }
            None => self.spans.push((hit.kind, start, end)),
        }
    }

    /// Glide the head toward `fraction`. Returns whether it moved.
    pub(super) fn advance(&mut self, fraction: f64) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.ticked).as_secs_f64();
        self.ticked = now;
        let gap = fraction.clamp(0.0, 1.0) - self.head;
        if gap <= 1e-4 {
            return false;
        }
        self.head += gap * (1.0 - (-elapsed / HEAD_EASE_SECONDS).exp());
        true
    }

    pub(super) fn percent(&self) -> u32 {
        (self.head * 100.0).round() as u32
    }
}

/// The fade from the live lane to the finished one.
#[derive(Clone, Copy)]
pub(super) struct Settle(Instant);

impl Settle {
    pub(super) fn begin() -> Self {
        Self(Instant::now())
    }

    pub(super) fn done(self) -> bool {
        self.0.elapsed() >= SETTLE
    }

    pub(super) fn opacity(self) -> f32 {
        let progress = (self.0.elapsed().as_secs_f32() / SETTLE.as_secs_f32()).min(1.0);
        0.2 + 0.8 * progress
    }
}

/// Where the head stands on the edit's timeline, in seconds.
fn head_time(c: &Clip, live: &Live) -> f64 {
    let m = &c.model;
    let source = m.metadata.duration_seconds * live.head;
    m.placed_segment_slots()
        .into_iter()
        .filter(|&(_, _, start, _)| source > start)
        .map(|(segment, at, start, end)| {
            at + (source.min(end) - start) / m.segment_speed(segment).max(1e-6)
        })
        .fold(0.0, f64::max)
}

/// The masks the lane shows: live finds, and the masks this scan leaves alone.
fn ranges(
    c: &Clip,
    live: &Live,
    targets: ScanTargets,
) -> Vec<(Option<usize>, RedactionKind, f64, f64)> {
    let replaced = |kind| match kind {
        RedactionKind::Face => targets.faces,
        RedactionKind::Text => targets.text,
        RedactionKind::Manual => false,
    };
    let kept = c.model.redactions.iter().enumerate().flat_map(|(i, mask)| {
        mask.spans
            .iter()
            .filter(move |_| !replaced(mask.kind))
            .map(move |span| (Some(i), mask.kind, span.start, span.end))
    });
    let found = live
        .spans
        .iter()
        .map(|&(kind, start, end)| (None, kind, start, end));
    redact::placed(&c.model, kept.chain(found))
}

pub(super) fn lane(
    c: &Clip,
    live: &Live,
    targets: ScanTargets,
    top: f32,
    scale: f32,
    width: f32,
    t: &Theme,
) -> El {
    let head_at = head_time(c, live);
    let head = (head_at as f32 * scale).clamp(0.0, width);
    let mut lane = el()
        .key("scan-lane")
        .absolute(0.0, top)
        .size(width, CLIP)
        .inert();
    // Before the first progress the whole lane waits under the light.
    lane = lane.child(
        el().absolute(0.0, 0.0)
            .size(if head > 1.0 { head } else { width }, CLIP)
            .radius(4.0)
            .fill(t.hover),
    );
    for group in group_redaction_ranges(&ranges(c, live, targets)) {
        let left = group.start as f32 * scale;
        let right = (group.end.min(head_at) as f32 * scale).min(head);
        if right - left < 1.0 {
            continue;
        }
        let color = redact::kind_color(group.majority_kind());
        lane = lane.child(
            el().absolute(left, 0.0)
                .size((right - left - 1.0).max(2.0), CLIP)
                .radius(4.0)
                .fill(tone(color, t).fill),
        );
    }
    lane.shader(ElementShader::new(&ShaderSpec::new(SWEEP)).with_clock())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::redaction::RedactionRect;

    fn hit(kind: RedactionKind, time: f64) -> ScanHit {
        ScanHit {
            time,
            kind,
            rect: RedactionRect {
                left: 0.1,
                top: 0.1,
                right: 0.2,
                bottom: 0.2,
            },
        }
    }

    #[test]
    fn nearby_hits_of_one_detector_grow_one_stretch() {
        let mut live = Live::default();
        live.add(&hit(RedactionKind::Face, 2.0));
        live.add(&hit(RedactionKind::Text, 2.0));
        live.add(&hit(RedactionKind::Face, 2.5));
        // The passes report out of order; an earlier sample still joins.
        live.add(&hit(RedactionKind::Face, 1.8));
        live.add(&hit(RedactionKind::Face, 9.0));
        assert_eq!(
            live.spans,
            vec![
                (RedactionKind::Face, 1.8, 2.625),
                (RedactionKind::Text, 2.0, 2.5),
                (RedactionKind::Face, 9.0, 9.125),
            ]
        );
    }

    #[test]
    fn the_head_only_moves_forward() {
        let mut live = Live::default();
        live.ticked = Instant::now() - Duration::from_secs(10);
        assert!(live.advance(0.5));
        assert_eq!(live.percent(), 50);
        assert!(!live.advance(0.2));
        assert_eq!(live.percent(), 50);
    }
}
