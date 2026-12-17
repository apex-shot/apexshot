//! Page-scroll measurement for redaction masks.
//!
//! Screen recordings scroll as rigid translations, so the redaction passes
//! measure the scroll once and move every mask with it. The pass decodes the
//! clip at a small grayscale size and estimates the translation between
//! consecutive frames from row and column projections, rejecting content
//! changes it cannot explain as a scroll (cuts). Masks then ride the measured
//! motion between detections and are extended until the face or value leaves
//! the frame.

use super::RedactionRect;
use anyhow::Context;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::Instant;

/// Width the motion pass decodes at. Small enough to be cheap, wide enough to
/// keep the page layout legible to the projections.
const ANALYSIS_WIDTH: u32 = 256;
/// Per-pixel luma difference that counts as content change.
const DIFF_THRESHOLD: u8 = 22;
/// Fewer changed pixels than this is treated as a still frame.
const MIN_MOVING_PIXELS: usize = 32;
/// Same, as a fraction of the frame.
const MIN_MOVING_FRACTION: f64 = 0.0005;
/// A frame where most pixels changed but no shift explains them is a cut.
const CUT_MOVING_FRACTION: f64 = 0.45;
/// Residual-to-unshifted SAD ratio below which a big change is a cut.
const CUT_CONFIDENCE: f64 = 0.18;
/// Vertical and horizontal search bounds, as fractions of the frame.
const MAX_SHIFT_Y: f64 = 0.25;
const MAX_SHIFT_X: f64 = 0.10;
/// Below this confidence a shift is too weak to propagate through.
const MIN_PROPAGATION_CONFIDENCE: f64 = 0.25;
/// A move smaller than this is not a scroll.
const MIN_SCROLL_SHIFT: f64 = 0.0015;
/// How far from a frame, in seconds, the moving steps that define its scroll
/// viewport are searched.
const VIEWPORT_SECONDS: f64 = 0.5;
/// The scroll viewport is grown by this fraction of the frame on every side,
/// so a rect sitting on the edge of the changed pixels is not trimmed.
const VIEWPORT_MARGIN: f64 = 0.015;
/// Mean adjacent-pixel variation below which a row or column is flat. A flat
/// band carries no evidence of scrolling either way, so it classifies as
/// ambiguous and stays inside the viewport when it sits between evidence.
const CLASSIFY_TEXTURE_FLOOR: f64 = 1.0;
/// Mean luma difference at or below which two aligned pixels count as
/// unchanged, allowing for the noise of a compressed video frame.
const CLASSIFY_NOISE_FLOOR: f64 = 3.0;
/// A scrolling row or column matches the shifted frame at less than this
/// fraction of its unshifted error.
const CLASSIFY_SCROLL_RATIO: f64 = 0.5;
/// A viewport must cover at least this fraction of the frame on each axis,
/// and [`CLASSIFY_MIN_PAGE_AREA`] of its area. A smaller match is a local
/// change, such as one column repainting while the rest of the page sits
/// still, not the page scrolling; clipping masks to it would cut them apart.
/// Such a step keeps no viewport and the run falls back to the changed pixels.
const CLASSIFY_MIN_PAGE: f64 = 0.25;
const CLASSIFY_MIN_PAGE_AREA: f64 = 0.30;
/// How long a track may be extended along the scroll, in seconds.
const MAX_LEAD_SECONDS: f64 = 1.5;
/// The text pass recognizes a moving page once per 0.1 s sample, so a value can
/// be on screen for almost a whole interval before a sample sees it.
const TEXT_SAMPLE_SECONDS: f64 = 0.1;
/// Samples a text track's lead and tail reach while the page moves. One sample
/// interval was not enough: a value entering the frame mid-interval can wait a
/// whole interval for a detection, and the next sample can still miss it while
/// it is on screen.
const TEXT_MOVING_LEAD_SAMPLES: f64 = 2.0;
/// A still period longer than this ends the scroll, so lead extension stops.
const STILL_STOP_SECONDS: f64 = 0.3;
/// How far the estimated page edge is pushed outward, past the classified
/// boundary. The classification works on cells of the analysis grid, so a
/// boundary can sit up to one cell inside the true edge; a quarter cell keeps the
/// page from cutting into real content by more than a few source pixels.
const PAGE_EDGE_MARGIN_X: f64 = 0.25 / ANALYSIS_WIDTH as f64;
const PAGE_EDGE_MARGIN_Y: f64 = 0.25 / 160.0;
/// Confident moving steps a stretch needs before its page can be estimated.
const PAGE_MIN_EVIDENCE: usize = 3;
/// Largest spread between the 5th and 95th percentile of one edge before the
/// steps are considered to disagree and the page is left unclipped.
const PAGE_MAX_SPREAD: f64 = 0.32;

/// The measured transition into one frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MotionStep {
    /// Normalized content shift from the previous frame to this one.
    pub(crate) shift: (f64, f64),
    /// Bounding box of the changed pixels, normalized, `None` when still.
    pub(crate) region: Option<RedactionRect>,
    /// Bounding box of the content that actually scrolled, normalized,
    /// `None` when no row scrolled or the estimate was not confident.
    pub(crate) viewport: Option<RedactionRect>,
    /// The whole page this step's scroll happened on, normalized: the
    /// scrolling content plus the static page furniture beside it (sidebars,
    /// scrollbars), with uniform bands below the page excluded. Used only to
    /// estimate one steady page per stretch; the text pass keeps
    /// [`ScrollMotion::viewport_at`].
    pub(crate) page_view: Option<RedactionRect>,
    /// How much better the shifted match is than no shift, `0..=1`.
    pub(crate) confidence: f64,
    /// Whether the content changed too much to be explained as a scroll.
    pub(crate) cut: bool,
    /// Whether this transition is a scroll the face pass should sample densely.
    pub(crate) moving: bool,
    /// Consecutive still time ending at this frame.
    pub(crate) still_seconds: f64,
}

/// Scroll measured across a clip. `steps[0]` is the identity step for the
/// first decoded frame; `steps[i]` is the transition into frame `i`.
pub(crate) struct ScrollMotion {
    frame_step: f64,
    steps: Vec<MotionStep>,
    cumulative: Vec<(f64, f64)>,
    /// One steady page rect per step, shared by every frame of the stretch
    /// between cuts. `None` when the stretch has no reliable evidence.
    pages: Vec<Option<RedactionRect>>,
}

impl ScrollMotion {
    /// Build a motion model from measured steps. Used by the tests; the scan
    /// fills it from [`analyze`].
    #[cfg(test)]
    pub(crate) fn from_steps(frame_step: f64, steps: Vec<MotionStep>) -> Self {
        let mut cumulative = Vec::with_capacity(steps.len());
        let mut sum = (0.0, 0.0);
        for step in &steps {
            sum.0 += step.shift.0;
            sum.1 += step.shift.1;
            cumulative.push(sum);
        }
        let pages = pages_for_steps(&steps);
        Self {
            frame_step,
            steps,
            cumulative,
            pages,
        }
    }

    /// Seconds per sampled frame.
    pub(crate) fn frame_step(&self) -> f64 {
        self.frame_step
    }

    /// Cumulative scroll offset at `time`, normalized. The text pass turns a
    /// value's detection centres into page-space anchors with it, so a rigid
    /// box can ride the measured scroll between detections.
    pub(crate) fn offset(&self, time: f64) -> (f64, f64) {
        self.offset_at(time)
    }

    /// The steady page rect of the stretch around `time`, or `None` when that
    /// stretch has no reliable evidence of a page. Every frame of a stretch,
    /// including pauses inside it and before the next cut, shares one rect, so
    /// a face mask clipped to it keeps a constant size as the page scrolls.
    pub(crate) fn page_at(&self, time: f64) -> Option<RedactionRect> {
        if self.steps.is_empty() || !(self.frame_step > 0.0) {
            return None;
        }
        let index = (time / self.frame_step)
            .round()
            .clamp(0.0, (self.pages.len() - 1) as f64) as usize;
        self.pages.get(index).copied().flatten()
    }

    /// Whether the page is scrolling within `pad` seconds of `time`. The face
    /// pass samples densely inside these ranges and sparsely outside them.
    pub(crate) fn is_moving(&self, time: f64, pad: f64) -> bool {
        if self.steps.is_empty() {
            return false;
        }
        let low = (time - pad).max(0.0);
        let high = time + pad;
        let first = (low / self.frame_step).floor().max(0.0) as usize;
        let last = ((high / self.frame_step).ceil() as usize).min(self.steps.len() - 1);
        if first > last {
            return false;
        }
        self.steps[first..=last].iter().any(|step| step.moving)
    }

    /// The measured transition into the frame nearest `time`. Diagnostics and
    /// validation use it to report what the estimator decided.
    #[cfg(test)]
    pub(crate) fn step_at(&self, time: f64) -> Option<MotionStep> {
        let index = (time / self.frame_step).round().max(0.0) as usize;
        self.steps.get(index).copied()
    }

    fn offset_at(&self, time: f64) -> (f64, f64) {
        if self.steps.is_empty() {
            return (0.0, 0.0);
        }
        let last = (self.steps.len() - 1) as f64;
        let position = (time / self.frame_step).clamp(0.0, last);
        let index = position.floor() as usize;
        let fraction = position - index as f64;
        let start = self.cumulative[index];
        match self.cumulative.get(index + 1) {
            Some(end) => (
                start.0 + (end.0 - start.0) * fraction,
                start.1 + (end.1 - start.1) * fraction,
            ),
            None => start,
        }
    }

    /// The transition indices that cover `from..=to`, clamped to the samples.
    fn transitions_between(&self, from: f64, to: f64) -> std::ops::RangeInclusive<usize> {
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        if self.steps.is_empty() {
            // Deliberately empty: there is no transition to visit.
            #[allow(clippy::reversed_empty_ranges)]
            return 1..=0;
        }
        let first = ((low / self.frame_step).floor() as isize + 1).max(1) as usize;
        let last = (high / self.frame_step).ceil() as isize;
        let last = last.clamp(0, self.steps.len() as isize - 1) as usize;
        first..=last
    }

    /// Normalized displacement from `from` to `to`, or `None` when a cut or a
    /// weak estimate lies between them.
    pub(crate) fn displacement(&self, from: f64, to: f64) -> Option<(f64, f64)> {
        if (to - from).abs() <= 1e-9 {
            return Some((0.0, 0.0));
        }
        for index in self.transitions_between(from, to) {
            let step = self.steps[index];
            if step.cut || step.confidence < MIN_PROPAGATION_CONFIDENCE {
                return None;
            }
        }
        let start = self.offset_at(from);
        let end = self.offset_at(to);
        Some((end.0 - start.0, end.1 - start.1))
    }

    /// Displacement for a rect: additionally refuses to move a rect that lies
    /// outside every moving region observed across the interval.
    pub(crate) fn displacement_for_rect(
        &self,
        rect: RedactionRect,
        from: f64,
        to: f64,
    ) -> Option<(f64, f64)> {
        let displacement = self.displacement(from, to)?;
        let mut saw_region = false;
        for index in self.transitions_between(from, to) {
            if let Some(region) = self.steps[index].region {
                saw_region = true;
                if rectangles_intersect(rect, region) {
                    return Some(displacement);
                }
            }
        }
        if saw_region {
            None
        } else {
            Some(displacement)
        }
    }

    /// Move `rect` from `from` to `to` along the measured scroll.
    pub(crate) fn propagate(
        &self,
        rect: RedactionRect,
        from: f64,
        to: f64,
    ) -> Option<RedactionRect> {
        let (dx, dy) = self.displacement_for_rect(rect, from, to)?;
        let moved = shift_rect(rect, dx, dy);
        visible(moved).then(|| clamp_rect(moved))
    }

    /// Largest per-frame displacement magnitude between `from` and `to`, used
    /// to dilate masks while the page moves so a face blurred across a frame
    /// stays covered. Cuts contribute nothing.
    pub(crate) fn max_step_shift(&self, from: f64, to: f64) -> (f64, f64) {
        let mut max: (f64, f64) = (0.0, 0.0);
        for index in self.transitions_between(from, to) {
            let step = self.steps[index];
            if step.cut {
                continue;
            }
            max.0 = max.0.max(step.shift.0.abs());
            max.1 = max.1.max(step.shift.1.abs());
        }
        max
    }

    /// Whether the interval holds enough motion to be worth propagating.
    pub(crate) fn has_scroll(&self, from: f64, to: f64) -> bool {
        self.displacement(from, to)
            .is_some_and(|(dx, dy)| dx.abs().max(dy.abs()) >= MIN_SCROLL_SHIFT)
    }

    /// The part of the frame that carries the scrolling content around `time`.
    ///
    /// A moving step classifies its rows and columns as scrolled content or
    /// fixed UI, so the union of those viewports over the surrounding run
    /// covers the page and not the bars, headers, footers, or sidebars around
    /// it. Only when no step in the run classified a viewport does it fall
    /// back to the union of changed pixels, which on a busy page spans the
    /// whole frame. The union grows over the whole run of adjacent moving
    /// steps, so it also covers the strips a fast scroll exposes one frame at
    /// a time. `None` when no confident scroll surrounds `time`, and then
    /// callers must leave their rects alone.
    pub(crate) fn viewport_at(&self, time: f64) -> Option<RedactionRect> {
        if self.steps.is_empty() || !(self.frame_step > 0.0) {
            return None;
        }
        let half = (VIEWPORT_SECONDS / self.frame_step).ceil() as isize;
        let centre = (time / self.frame_step).round() as isize;
        let first = (centre - half).max(0) as usize;
        let last = ((centre + half) as usize).min(self.steps.len() - 1);
        // The nearest moving step at or after the frame seeds the run; a frame
        // in a pause just before the scroll starts uses the last step before
        // it.
        let mut seed = None;
        for index in first..=last {
            if self.step_shows_scroll(index) {
                seed = Some(index);
                if index as isize >= centre {
                    break;
                }
            }
        }
        let seed = seed?;
        // The run of adjacent moving steps bounds the page in time; the union
        // of their classified viewports bounds it in space. A run without a
        // classified viewport falls back to the changed-pixel boxes.
        let mut run = vec![seed];
        let mut index = seed;
        while index > 0 && self.step_shows_scroll(index - 1) {
            index -= 1;
            run.push(index);
        }
        let mut index = seed;
        while index + 1 < self.steps.len() && self.step_shows_scroll(index + 1) {
            index += 1;
            run.push(index);
        }
        let union = run
            .iter()
            .filter_map(|&index| self.steps[index].viewport)
            .reduce(bounding_union)
            .or_else(|| {
                run.iter()
                    .filter_map(|&index| self.steps[index].region)
                    .reduce(bounding_union)
            })?;
        RedactionRect::from_corners(
            (
                (union.left - VIEWPORT_MARGIN).max(0.0),
                (union.top - VIEWPORT_MARGIN).max(0.0),
            ),
            (
                (union.right + VIEWPORT_MARGIN).min(1.0),
                (union.bottom + VIEWPORT_MARGIN).min(1.0),
            ),
        )
    }

    /// Whether a step carries a confident scroll and a classified viewport or
    /// the changed pixels that show where it happened.
    fn step_shows_scroll(&self, index: usize) -> bool {
        self.steps.get(index).is_some_and(|step| {
            step.moving
                && !step.cut
                && step.confidence >= MIN_PROPAGATION_CONFIDENCE
                && (step.viewport.is_some() || step.region.is_some())
        })
    }

    fn step_allows(&self, index: usize) -> bool {
        match self.steps.get(index) {
            Some(step) => {
                !step.cut
                    && step.confidence >= MIN_PROPAGATION_CONFIDENCE
                    && step.still_seconds <= STILL_STOP_SECONDS
            }
            None => false,
        }
    }

    /// Extend a rect along the scroll from `time` while the motion is confident
    /// and the rect is still partly visible, up to [`MAX_LEAD_SECONDS`]. Spans
    /// are contiguous and returned in time order.
    #[cfg(test)]
    pub(crate) fn lead_spans(
        &self,
        rect: RedactionRect,
        time: f64,
        duration: f64,
        forward: bool,
    ) -> Vec<(f64, f64, RedactionRect)> {
        self.lead_spans_capped(rect, time, duration, forward, f64::INFINITY)
    }

    /// Lead spans that also stop as soon as the next propagated span
    /// would exceed `max_area` square normalized units, so an uncertain motion
    /// estimate cannot grow a mask into a large rectangle.
    ///
    /// Each span carries only the rect at the frame it starts on, never the
    /// union of that frame and the next: spans sit on the native frame grid,
    /// and a union over two frames is what stretched a face mask into a column
    /// while the page scrolled.
    pub(crate) fn lead_spans_capped(
        &self,
        rect: RedactionRect,
        time: f64,
        duration: f64,
        forward: bool,
        max_area: f64,
    ) -> Vec<(f64, f64, RedactionRect)> {
        self.extend_spans(
            rect,
            time,
            duration,
            forward,
            LeadLimits {
                seconds: MAX_LEAD_SECONDS,
                region_gated: true,
                max_area,
                union_spans: false,
            },
        )
    }

    /// Lead or tail for a text track. Text is recognized once per sample rather
    /// than on every frame, so a value can be on screen for almost a whole
    /// interval before a sample sees it, and likewise after the last one. The
    /// extension therefore rides the measured scroll without requiring the rect
    /// to intersect each step's changed-pixel region: during a uniform fast
    /// scroll that region collapses onto the newly exposed edge strip, which a
    /// value entering mid-frame never touches. The two-interval cap keeps the
    /// mask from growing without limit; `still_seconds` bounds it while the
    /// page is not moving.
    pub(crate) fn lead_spans_unregioned(
        &self,
        rect: RedactionRect,
        time: f64,
        duration: f64,
        forward: bool,
        still_seconds: f64,
    ) -> Vec<(f64, f64, RedactionRect)> {
        let seconds = if self.is_moving(time, TEXT_SAMPLE_SECONDS) {
            TEXT_SAMPLE_SECONDS * TEXT_MOVING_LEAD_SAMPLES
        } else {
            still_seconds
        };
        self.extend_spans(
            rect,
            time,
            duration,
            forward,
            LeadLimits {
                seconds,
                region_gated: false,
                max_area: f64::INFINITY,
                union_spans: true,
            },
        )
    }

    /// Shared implementation for [`Self::lead_spans_capped`] and
    /// [`Self::lead_spans_unregioned`]. `limits.region_gated` keeps the face
    /// pass from following motion the changed pixels do not corroborate; text
    /// tracks skip that gate and rely on the interval cap instead.
    fn extend_spans(
        &self,
        rect: RedactionRect,
        time: f64,
        duration: f64,
        forward: bool,
        limits: LeadLimits,
    ) -> Vec<(f64, f64, RedactionRect)> {
        let mut spans = Vec::new();
        let mut current = rect;
        let mut at = time;
        let mut elapsed = 0.0;
        let mut index = (at / self.frame_step).round() as isize;
        if forward {
            index += 1;
        }
        while elapsed + self.frame_step <= limits.seconds + 1e-9 {
            if forward {
                if index as usize >= self.steps.len() || at + self.frame_step > duration + 1e-9 {
                    break;
                }
                let step_index = index as usize;
                if !self.step_allows(step_index) {
                    break;
                }
                let step = self.steps[step_index];
                if limits.region_gated {
                    if let Some(region) = step.region {
                        if !rectangles_intersect(current, region) {
                            break;
                        }
                    }
                }
                let moved = shift_rect(current, step.shift.0, step.shift.1);
                if !visible(moved) {
                    break;
                }
                let union = bounding_union(current, moved);
                if rect_area(union) > limits.max_area + 1e-12 {
                    break;
                }
                let next = (at + self.frame_step).min(duration);
                // A span covers exactly the frame it starts on, so it carries
                // that frame's rect. The union is only the growth test.
                spans.push((at, next, if limits.union_spans { union } else { current }));
                current = moved;
                at = next;
                index += 1;
            } else {
                if index < 1 || at <= 1e-9 {
                    break;
                }
                let step_index = index as usize;
                if !self.step_allows(step_index) {
                    break;
                }
                let step = self.steps[step_index];
                let moved = shift_rect(current, -step.shift.0, -step.shift.1);
                if !visible(moved) {
                    break;
                }
                if limits.region_gated {
                    if let Some(region) = step.region {
                        if !rectangles_intersect(moved, region) {
                            break;
                        }
                    }
                }
                let union = bounding_union(moved, current);
                if rect_area(union) > limits.max_area + 1e-12 {
                    break;
                }
                let previous = (at - self.frame_step).max(0.0);
                // The span covers `previous..at`, so it carries the rect at
                // `previous` (never the union with the later frame).
                spans.push((previous, at, if limits.union_spans { union } else { moved }));
                current = moved;
                at = previous;
                index -= 1;
            }
            elapsed += self.frame_step;
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        spans
    }
}

/// How far and how loosely a lead extension may follow the scroll.
struct LeadLimits {
    /// Longest extension along the scroll, in seconds.
    seconds: f64,
    /// Whether a step's changed-pixel region must overlap the rect.
    region_gated: bool,
    /// Largest the next span's union may grow, in normalized area.
    max_area: f64,
    /// Whether each span carries the union of its own frame and the next. The
    /// text pass keeps its historical union; the face pass carries only the
    /// rect at the frame the span starts on.
    union_spans: bool,
}

/// One measured frame-to-frame transition, in pixels, before normalizing.
#[derive(Clone, Copy, Debug)]
struct FrameEstimate {
    dx: i32,
    dy: i32,
    confidence: f64,
    region: Option<(u32, u32, u32, u32)>,
    viewport: Option<(u32, u32, u32, u32)>,
    page_view: Option<(u32, u32, u32, u32)>,
    still: bool,
    cut: bool,
}

/// Analyze a recording's scroll. The pass decodes small grayscale frames, so
/// it costs a fraction of the face or text passes.
pub(crate) fn analyze(path: &Path, duration: f64) -> anyhow::Result<ScrollMotion> {
    let started = Instant::now();
    let metadata = crate::recording::editor::ffmpeg::probe_metadata(path)
        .context("could not read the video dimensions for the scroll pass")?;
    let frame_rate = if metadata.frame_rate.is_finite() && metadata.frame_rate > 1.0 {
        metadata.frame_rate
    } else {
        30.0
    };
    let frame_step = 1.0 / frame_rate;
    let (mut width, mut height) = (metadata.width.max(2), metadata.height.max(2));
    if width > ANALYSIS_WIDTH {
        height = ((u64::from(height) * u64::from(ANALYSIS_WIDTH) / u64::from(width.max(1))) as u32)
            .max(2);
        width = ANALYSIS_WIDTH;
    }
    let filter = format!("fps={frame_rate},scale={width}:{height}:flags=area,format=gray");

    let mut child =
        super::priority::background(&mut crate::recording::editor::ffmpeg::ffmpeg_command())
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-vf",
                filter.as_str(),
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start ffmpeg for the scroll pass")?;
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("ffmpeg stdout pipe was not captured for the scroll pass");
        }
    };

    let frame_len = width as usize * height as usize;
    let mut previous = vec![0u8; frame_len];
    let mut current = vec![0u8; frame_len];
    let mut steps = Vec::new();
    let mut decode = 0.0_f64;
    let mut estimate = 0.0_f64;
    let mut index = 0usize;
    let mut cuts = 0usize;
    let mut moving = 0usize;
    let mut still_seconds = 0.0;
    let mut have_previous = false;

    loop {
        if index as f64 * frame_step > duration + frame_step {
            break;
        }
        let read_started = Instant::now();
        let frame = read_gray(&mut stdout, &mut current);
        decode += read_started.elapsed().as_secs_f64();
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        if !frame {
            break;
        }
        if !have_previous {
            steps.push(MotionStep {
                confidence: 1.0,
                ..MotionStep::default()
            });
            std::mem::swap(&mut previous, &mut current);
            have_previous = true;
            index += 1;
            continue;
        }
        let estimate_started = Instant::now();
        let measured = estimate_translation(&previous, &current, width as usize, height as usize);
        estimate += estimate_started.elapsed().as_secs_f64();
        let shift = (
            f64::from(measured.dx) / f64::from(width),
            f64::from(measured.dy) / f64::from(height),
        );
        let is_scrolling =
            !measured.still && shift.0.abs().max(shift.1.abs()) >= 1.0 / f64::from(height);
        if is_scrolling {
            still_seconds = 0.0;
            moving += 1;
        } else {
            still_seconds += frame_step;
        }
        let cut = is_cut(&measured);
        if cut {
            cuts += 1;
        }
        steps.push(MotionStep {
            shift: if cut { (0.0, 0.0) } else { shift },
            region: measured
                .region
                .map(|(left, top, right, bottom)| RedactionRect {
                    left: f64::from(left) / f64::from(width),
                    top: f64::from(top) / f64::from(height),
                    right: f64::from(right) / f64::from(width),
                    bottom: f64::from(bottom) / f64::from(height),
                }),
            viewport: measured
                .viewport
                .map(|(left, top, right, bottom)| RedactionRect {
                    left: f64::from(left) / f64::from(width),
                    top: f64::from(top) / f64::from(height),
                    right: f64::from(right) / f64::from(width),
                    bottom: f64::from(bottom) / f64::from(height),
                }),
            page_view: measured
                .page_view
                .map(|(left, top, right, bottom)| RedactionRect {
                    left: f64::from(left) / f64::from(width),
                    top: f64::from(top) / f64::from(height),
                    right: f64::from(right) / f64::from(width),
                    bottom: f64::from(bottom) / f64::from(height),
                }),
            confidence: measured.confidence,
            cut,
            moving: is_scrolling,
            still_seconds,
        });
        std::mem::swap(&mut previous, &mut current);
        index += 1;
    }
    let _ = child.kill();
    let _ = child.wait();

    let mut cumulative = Vec::with_capacity(steps.len());
    let mut sum = (0.0, 0.0);
    for step in &steps {
        sum.0 += step.shift.0;
        sum.1 += step.shift.1;
        cumulative.push(sum);
    }
    let pages = pages_for_steps(&steps);
    eprintln!(
        "[apexshot-redact] motion pass: {} frames in {:.1}s (decode {:.1}s, estimate {:.1}s, \
         {moving} moving, {cuts} cuts, {width}x{height} gray)",
        steps.len(),
        started.elapsed().as_secs_f64(),
        decode,
        estimate,
    );
    Ok(ScrollMotion {
        frame_step,
        steps,
        cumulative,
        pages,
    })
}

fn is_cut(measured: &FrameEstimate) -> bool {
    measured.cut
}

fn read_gray(stdout: &mut impl Read, buffer: &mut [u8]) -> anyhow::Result<bool> {
    let mut filled = 0usize;
    while filled < buffer.len() {
        match stdout.read(&mut buffer[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => anyhow::bail!("ffmpeg ended the scroll pass inside a frame"),
            Ok(read) => filled += read,
            Err(error) => return Err(error).context("could not read scroll pass frames"),
        }
    }
    Ok(true)
}

/// Estimate the content translation between two grayscale frames. The shift
/// is the offset of `current` relative to `previous`: it is positive when the
/// content moved down or right.
fn estimate_translation(
    previous: &[u8],
    current: &[u8],
    width: usize,
    height: usize,
) -> FrameEstimate {
    let frame_len = width * height;
    if previous == current
        || previous.len() < frame_len
        || current.len() < frame_len
        || width < 8
        || height < 8
    {
        return FrameEstimate {
            dx: 0,
            dy: 0,
            confidence: 1.0,
            region: None,
            viewport: None,
            page_view: None,
            still: true,
            cut: false,
        };
    }
    let mut changed = 0usize;
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0usize, 0usize);
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let difference = previous[row + x].abs_diff(current[row + x]);
            if difference > DIFF_THRESHOLD {
                changed += 1;
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    let moving_fraction = changed as f64 / frame_len as f64;
    if changed < MIN_MOVING_PIXELS || moving_fraction < MIN_MOVING_FRACTION {
        return FrameEstimate {
            dx: 0,
            dy: 0,
            confidence: 1.0,
            region: None,
            viewport: None,
            page_view: None,
            still: true,
            cut: false,
        };
    }

    // Row projection first: vertical scroll dominates screen recordings.
    let previous_rows = row_means(previous, width, height);
    let current_rows = row_means(current, width, height);
    let max_dy = ((height as f64 * MAX_SHIFT_Y) as i32).max(1);
    let mut best_dy = 0i32;
    let mut best_row_cost = f64::INFINITY;
    for dy in -max_dy..=max_dy {
        let cost = projected_cost(&previous_rows, &current_rows, dy);
        if cost < best_row_cost {
            best_row_cost = cost;
            best_dy = dy;
        }
    }

    // Column projection with the rows aligned gives the horizontal shift.
    // Horizontal scroll is rare, so a tie at zero keeps the shift zero.
    let previous_columns = column_means(previous, width, height, 0);
    let current_columns = column_means(current, width, height, best_dy);
    let max_dx = ((width as f64 * MAX_SHIFT_X) as i32).max(1);
    let zero_cost = projected_cost(&previous_columns, &current_columns, 0);
    let mut best_dx = 0i32;
    let mut best_column_cost = zero_cost;
    for dx in -max_dx..=max_dx {
        let cost = projected_cost(&previous_columns, &current_columns, dx);
        if cost < best_column_cost * 0.92 {
            best_column_cost = cost;
            best_dx = dx;
        }
    }

    // Confidence: how much better the shifted match is than no shift at all,
    // measured on the changed box.
    let region = (left as u32, top as u32, right as u32, bottom as u32);
    let shifted = sampled_sad(previous, current, width, height, best_dx, best_dy, region);
    let unshifted = sampled_sad(previous, current, width, height, 0, 0, region);
    let confidence = if unshifted <= 0.5 {
        1.0
    } else {
        (1.0 - shifted / unshifted).clamp(0.0, 1.0)
    };
    let at_search_bound = best_dy.abs() >= max_dy || best_dx.abs() >= max_dx;
    let cut = (moving_fraction >= CUT_MOVING_FRACTION && confidence < CUT_CONFIDENCE)
        || (at_search_bound && shifted > unshifted * 0.9);
    let still = best_dx == 0 && best_dy == 0;
    // Only a confident, non-cut scroll tells the page apart from the fixed UI
    // around it; anything weaker falls back to the changed-pixel box.
    let (viewport, page_view) = if still || cut || confidence < MIN_PROPAGATION_CONFIDENCE {
        (None, None)
    } else {
        classify_viewports(previous, current, width, height, best_dx, best_dy)
    };
    FrameEstimate {
        dx: best_dx,
        dy: best_dy,
        confidence,
        region: Some(region),
        viewport,
        page_view,
        still,
        cut,
    }
}

/// A row's or column's verdict when telling scrolled content from fixed UI.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AxisClass {
    /// Textured content that matches the shifted frame: the page moved here.
    Scrolling,
    /// Textured content that matches its own place and not the shifted frame:
    /// fixed UI that did not move.
    Static,
    /// Flat or inconclusive; kept inside the viewport when between evidence.
    Ambiguous,
}

/// The area of `current` that carries content matching the shifted frame,
/// together with the whole page that content sits on.
///
/// A row (or column) of the page has a large error against its own place in
/// the previous frame and a small one against the place the measured shift
/// points at; fixed UI is the reverse. Flat bands are ambiguous and stay
/// inside once they sit between fixed bands and scrolling ones.
///
/// The columns come first and bound the page horizontally; the rows are then
/// measured over that span only, so a static sidebar does not make a blank
/// band of the page look textured. Vertical bounds come from the rows without
/// a horizontal span costing nothing, and without a scrolling row there is no
/// confident vertical scroll at all.
fn classify_viewports(
    previous: &[u8],
    current: &[u8],
    width: usize,
    height: usize,
    dx: i32,
    dy: i32,
) -> (Option<(u32, u32, u32, u32)>, Option<(u32, u32, u32, u32)>) {
    if width < 8 || height < 8 || (dx == 0 && dy == 0) {
        return (None, None);
    }
    let mut column_texture = vec![0u32; width];
    let mut column_static = vec![0u32; width];
    let mut column_shifted = vec![0u32; width];
    let mut column_shifted_count = vec![0u32; width];
    let mut row_texture = vec![0u32; height];
    let mut row_static = vec![0u32; height];
    let mut row_shifted = vec![0u32; height];
    let mut row_shifted_count = vec![0u32; height];
    for y in 0..height {
        let row = y * width;
        let source_y = y as i32 - dy;
        let source_row_in_bounds = source_y >= 0 && (source_y as usize) < height;
        let source_row = source_y.max(0) as usize * width;
        for x in 0..width {
            let value = current[row + x];
            let static_error = u32::from(previous[row + x].abs_diff(value));
            row_static[y] += static_error;
            column_static[x] += static_error;
            if x + 1 < width {
                row_texture[y] += u32::from(value.abs_diff(current[row + x + 1]));
            }
            if y + 1 < height {
                column_texture[x] += u32::from(value.abs_diff(current[row + width + x]));
            }
            let source_x = x as i32 - dx;
            if source_row_in_bounds && source_x >= 0 && (source_x as usize) < width {
                let shifted_error =
                    u32::from(previous[source_row + source_x as usize].abs_diff(value));
                row_shifted[y] += shifted_error;
                column_shifted[x] += shifted_error;
                row_shifted_count[y] += 1;
                column_shifted_count[x] += 1;
            }
        }
    }
    let columns = classify_axis(
        &column_texture,
        height.saturating_sub(1),
        &column_static,
        height,
        &column_shifted,
        &column_shifted_count,
    );
    // Without a scrolling column the page spans the frame's full width, and
    // the rows from the first pass are already measured over that span.
    let (left, right) = axis_bounds(&columns).unwrap_or((0, width));
    if left >= right {
        return (None, None);
    }
    if left > 0 || right < width {
        row_texture.fill(0);
        row_static.fill(0);
        row_shifted.fill(0);
        row_shifted_count.fill(0);
        for y in 0..height {
            let row = y * width;
            let source_y = y as i32 - dy;
            let source_row_in_bounds = source_y >= 0 && (source_y as usize) < height;
            let source_row = source_y.max(0) as usize * width;
            for x in left..right {
                let value = current[row + x];
                row_static[y] += u32::from(previous[row + x].abs_diff(value));
                if x + 1 < right {
                    row_texture[y] += u32::from(value.abs_diff(current[row + x + 1]));
                }
                let source_x = x as i32 - dx;
                if source_row_in_bounds && source_x >= 0 && (source_x as usize) < width {
                    row_shifted[y] +=
                        u32::from(previous[source_row + source_x as usize].abs_diff(value));
                    row_shifted_count[y] += 1;
                }
            }
        }
    }
    let span = right - left;
    let rows = classify_axis(
        &row_texture,
        span.saturating_sub(1),
        &row_static,
        span,
        &row_shifted,
        &row_shifted_count,
    );
    let (top, bottom) = match axis_bounds(&rows) {
        Some(bounds) => bounds,
        None => return (None, None),
    };
    if top >= bottom {
        return (None, None);
    }
    let width_fraction = (right - left) as f64 / width as f64;
    let height_fraction = (bottom - top) as f64 / height as f64;
    if width_fraction < CLASSIFY_MIN_PAGE
        || height_fraction < CLASSIFY_MIN_PAGE
        || width_fraction * height_fraction < CLASSIFY_MIN_PAGE_AREA
    {
        return (None, None);
    }
    let page = page_bounds(&columns, &rows, left, right, top, width, height);
    (
        Some((left as u32, top as u32, right as u32, bottom as u32)),
        page,
    )
}

/// The whole page the scrolling rows belong to, in analysis cells.
///
/// Horizontally the page includes the fixed furniture directly beside the
/// scrolling content (a sidebar on the left, a scrollbar on the right), so the
/// page is not cut off at the content edge. Vertically it stops at the last
/// row that actually scrolled: the uniform bands below the page are
/// ambiguous, and keeping them was what let a mask spill down into a dock.
fn page_bounds(
    columns: &[AxisClass],
    rows: &[AxisClass],
    left: usize,
    right: usize,
    top: usize,
    width: usize,
    height: usize,
) -> Option<(u32, u32, u32, u32)> {
    let mut page_left = left;
    while page_left > 0 && columns[page_left - 1] == AxisClass::Static {
        page_left -= 1;
    }
    // One flat band against the page is ambiguous: it may be the page's own
    // margin. Include it so the page does not stop a cell short of its edge.
    if page_left > 0 && columns[page_left - 1] == AxisClass::Ambiguous {
        page_left -= 1;
    }
    let mut page_right = right;
    while page_right < width && columns[page_right] == AxisClass::Static {
        page_right += 1;
    }
    if page_right < width && columns[page_right] == AxisClass::Ambiguous {
        page_right += 1;
    }
    let last_scrolling = rows
        .iter()
        .rposition(|class| *class == AxisClass::Scrolling)?;
    let mut page_top = top;
    if page_top > 0 && rows[page_top - 1] == AxisClass::Ambiguous {
        page_top -= 1;
    }
    // The bottom stops at the last row that scrolled. A uniform band below it
    // is as likely to be the dock or desktop as the page's own margin, and
    // including it made masks spill; the upper-percentile vote already errs
    // toward the larger page when a transient overlay hides the last rows.
    let page_bottom = last_scrolling + 1;
    if page_left >= page_right || page_top >= page_bottom || page_bottom > height {
        return None;
    }
    Some((
        page_left as u32,
        page_top as u32,
        page_right as u32,
        page_bottom as u32,
    ))
}

/// One steady page rect for every frame of each stretch between cuts.
fn pages_for_steps(steps: &[MotionStep]) -> Vec<Option<RedactionRect>> {
    let mut pages = vec![None; steps.len()];
    let mut start = 0usize;
    while start < steps.len() {
        let mut end = start + 1;
        while end < steps.len() && !steps[end].cut {
            end += 1;
        }
        let rect = page_rect_for(&steps[start..end]);
        for page in &mut pages[start..end] {
            *page = rect;
        }
        start = end;
    }
    pages
}

/// The weighted per-edge vote that turns a stretch's per-step page
/// classifications into one rect. Each step votes with its displacement, so a
/// long clean scroll outweighs a step that barely moved. The median of each
/// edge is used rather than a union, so one misclassified step cannot stretch
/// the page, and the edges are then pushed a fraction of a cell outward so a
/// boundary that sat inside the true page does not cut into it.
fn page_rect_for(steps: &[MotionStep]) -> Option<RedactionRect> {
    let mut edges: [Vec<(f64, f64)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for step in steps {
        if !step.moving || step.cut || step.confidence < MIN_PROPAGATION_CONFIDENCE {
            continue;
        }
        let Some(page) = step.page_view else {
            continue;
        };
        let weight = step.shift.0.abs().max(step.shift.1.abs()).max(1e-6);
        for (index, value) in [page.left, page.top, page.right, page.bottom]
            .into_iter()
            .enumerate()
        {
            edges[index].push((value, weight));
        }
    }
    if edges[0].len() < PAGE_MIN_EVIDENCE {
        return None;
    }
    let percentile = |index: usize, percent: f64| weighted_percentile(&edges[index], percent);
    let spread = (0..4)
        .map(|index| percentile(index, 95.0) - percentile(index, 5.0))
        .fold(0.0_f64, f64::max);
    if spread > PAGE_MAX_SPREAD {
        return None;
    }
    let left = percentile(0, 10.0) - PAGE_EDGE_MARGIN_X;
    let top = percentile(1, 50.0) - PAGE_EDGE_MARGIN_Y;
    // The bottom of the page is the direction a transient overlay (a status
    // bar or a toolbar over the last rows) hides, so take the upper end of the
    // evidence rather than its middle. The right edge gets the same treatment
    // because its scrollbar and margin sit beyond the scrolling content.
    let right = percentile(2, 90.0) + PAGE_EDGE_MARGIN_X;
    let bottom = percentile(3, 90.0) + PAGE_EDGE_MARGIN_Y;
    RedactionRect::from_corners(
        (left.max(0.0), top.max(0.0)),
        (right.min(1.0), bottom.min(1.0)),
    )
}

/// Weighted percentile of `values` (`value`, `weight`), linear at the crossing.
fn weighted_percentile(values: &[(f64, f64)], percent: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = sorted.iter().map(|(_, weight)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return sorted[sorted.len() / 2].0;
    }
    let target = total * percent / 100.0;
    let mut accumulated = 0.0;
    for (value, weight) in &sorted {
        accumulated += weight.max(0.0);
        if accumulated >= target {
            return *value;
        }
    }
    sorted[sorted.len() - 1].0
}

/// Classify every row or column from its texture and its aligned and shifted
/// mean errors.
fn classify_axis(
    texture_sum: &[u32],
    texture_span: usize,
    static_sum: &[u32],
    static_span: usize,
    shifted_sum: &[u32],
    shifted_count: &[u32],
) -> Vec<AxisClass> {
    let texture_span = texture_span.max(1) as f64;
    let static_span = static_span.max(1) as f64;
    texture_sum
        .iter()
        .enumerate()
        .map(|(index, &texture)| {
            let count = shifted_count[index];
            let texture = f64::from(texture) / texture_span;
            if count == 0 || texture < CLASSIFY_TEXTURE_FLOOR {
                return AxisClass::Ambiguous;
            }
            let static_error = f64::from(static_sum[index]) / static_span;
            let shifted_error = f64::from(shifted_sum[index]) / f64::from(count);
            if static_error > CLASSIFY_NOISE_FLOOR
                && shifted_error < static_error * CLASSIFY_SCROLL_RATIO
            {
                AxisClass::Scrolling
            } else if static_error <= CLASSIFY_NOISE_FLOOR && shifted_error > CLASSIFY_NOISE_FLOOR {
                AxisClass::Static
            } else {
                AxisClass::Ambiguous
            }
        })
        .collect()
}

/// The span from just past the last static row or column above the first
/// scrolling one to the first static one below the last scrolling one.
fn axis_bounds(classes: &[AxisClass]) -> Option<(usize, usize)> {
    let first = classes
        .iter()
        .position(|class| *class == AxisClass::Scrolling)?;
    let last = classes
        .iter()
        .rposition(|class| *class == AxisClass::Scrolling)?;
    let start = classes[..first]
        .iter()
        .rposition(|class| *class == AxisClass::Static)
        .map_or(0, |index| index + 1);
    let end = classes[last + 1..]
        .iter()
        .position(|class| *class == AxisClass::Static)
        .map_or(classes.len(), |index| last + 1 + index);
    (start < end).then_some((start, end))
}

/// Maximum per-row (or per-column) mean luma difference counted by the
/// projection cost, so a few unmoved bands cannot outvote the moving page.
const PROJECTION_CLIP: f64 = 20.0;

fn row_means(gray: &[u8], width: usize, height: usize) -> Vec<f64> {
    let mut means = vec![0.0; height];
    for (y, mean) in means.iter_mut().enumerate() {
        let row = y * width;
        let sum: u32 = gray[row..row + width]
            .iter()
            .map(|&value| u32::from(value))
            .sum();
        *mean = f64::from(sum) / width as f64;
    }
    means
}

fn column_means(gray: &[u8], width: usize, height: usize, offset_y: i32) -> Vec<f64> {
    let mut sums = vec![0u32; width];
    let mut rows = 0u32;
    for y in 0..height {
        let source_y = y as i32 + offset_y;
        if source_y < 0 || source_y >= height as i32 {
            continue;
        }
        rows += 1;
        let row = source_y as usize * width;
        for (x, sum) in sums.iter_mut().enumerate() {
            *sum += u32::from(gray[row + x]);
        }
    }
    let rows = rows.max(1) as f64;
    sums.into_iter().map(|sum| f64::from(sum) / rows).collect()
}

/// Clipped absolute difference between two projections at an integer shift.
fn projected_cost(previous: &[f64], current: &[f64], shift: i32) -> f64 {
    let len = previous.len() as i32;
    let mut total = 0.0;
    let mut count = 0u64;
    for index in 0..len {
        let other = index + shift;
        if other < 0 || other >= len {
            continue;
        }
        total += (previous[index as usize] - current[other as usize])
            .abs()
            .min(PROJECTION_CLIP);
        count += 1;
    }
    if count == 0 {
        f64::INFINITY
    } else {
        total / count as f64
    }
}

/// Mean absolute difference on a stride-2 sample of the changed box, with the
/// current frame shifted by (`dx`, `dy`).
fn sampled_sad(
    previous: &[u8],
    current: &[u8],
    width: usize,
    height: usize,
    dx: i32,
    dy: i32,
    region: (u32, u32, u32, u32),
) -> f64 {
    let mut total = 0u64;
    let mut count = 0u64;
    let left = region.0 as usize;
    let top = region.1 as usize;
    let right = region.2 as usize;
    let bottom = region.3 as usize;
    let mut y = top;
    while y < bottom {
        let mut x = left;
        while x < right {
            let source_x = x as i32 + dx;
            let source_y = y as i32 + dy;
            if source_x >= 0
                && source_y >= 0
                && (source_x as usize) < width
                && (source_y as usize) < height
            {
                let a = previous[y * width + x];
                let b = current[source_y as usize * width + source_x as usize];
                total += u64::from(a.abs_diff(b));
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if count == 0 {
        0.0
    } else {
        total as f64 / count as f64
    }
}

/// Move a rect by normalized `(dx, dy)` without clamping.
pub(crate) fn shift_rect(rect: RedactionRect, dx: f64, dy: f64) -> RedactionRect {
    RedactionRect {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

/// Whether any part of the rect is inside the frame.
pub(crate) fn visible(rect: RedactionRect) -> bool {
    rect.left < 1.0 && rect.right > 0.0 && rect.top < 1.0 && rect.bottom > 0.0
}

/// Clamp a partly visible rect into the frame.
pub(crate) fn clamp_rect(rect: RedactionRect) -> RedactionRect {
    RedactionRect {
        left: rect.left.clamp(0.0, 1.0),
        top: rect.top.clamp(0.0, 1.0),
        right: rect.right.clamp(0.0, 1.0),
        bottom: rect.bottom.clamp(0.0, 1.0),
    }
}

/// Whether two rects overlap at all.
pub(crate) fn rectangles_intersect(a: RedactionRect, b: RedactionRect) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

/// The shared part of two rects, or `None` when they do not meet.
pub(crate) fn overlap(a: RedactionRect, b: RedactionRect) -> Option<RedactionRect> {
    if a.left >= b.right || a.right <= b.left || a.top >= b.bottom || a.bottom <= b.top {
        return None;
    }
    RedactionRect::from_corners(
        (a.left.max(b.left), a.top.max(b.top)),
        (a.right.min(b.right), a.bottom.min(b.bottom)),
    )
}

pub(crate) fn bounding_union(a: RedactionRect, b: RedactionRect) -> RedactionRect {
    RedactionRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// Area of a normalized rect, clamped at zero for degenerate inputs.
fn rect_area(rect: RedactionRect) -> f64 {
    (rect.right - rect.left).max(0.0) * (rect.bottom - rect.top).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> RedactionRect {
        RedactionRect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Paint a pattern that shifts vertically with `dy` inside a page area,
    /// leaving a static header band at the top.
    fn scrolled_frames(width: usize, height: usize, dy: i32, header: usize) -> (Vec<u8>, Vec<u8>) {
        let mut previous = vec![0u8; width * height];
        let mut current = vec![0u8; width * height];
        for y in 0..height {
            for x in 0..width {
                let pattern = ((x * 13 + y * 7) % 251) as u8;
                previous[y * width + x] = pattern;
                let source_y = y as i32 - dy;
                let inside_page = y >= header;
                current[y * width + x] = if inside_page && source_y >= header as i32 {
                    ((x * 13 + source_y as usize * 7) % 251) as u8
                } else if y < header {
                    pattern
                } else {
                    0
                };
            }
        }
        (previous, current)
    }

    #[test]
    fn translation_estimate_tracks_vertical_scroll_with_a_static_header() {
        let (previous, current) = scrolled_frames(160, 120, 6, 20);
        let measured = estimate_translation(&previous, &current, 160, 120);
        assert_eq!(measured.dx, 0);
        assert_eq!(measured.dy, 6);
        assert!(!measured.still);
        assert!(!is_cut(&measured), "confidence {}", measured.confidence);
        assert!(measured.region.is_some());
    }

    #[test]
    fn a_replaced_frame_is_a_cut() {
        let width = 120;
        let height = 80;
        let previous = vec![10u8; width * height];
        let mut current = vec![0u8; width * height];
        for (index, value) in current.iter_mut().enumerate() {
            *value = ((index * 37) % 251) as u8;
        }
        let measured = estimate_translation(&previous, &current, width, height);
        assert!(is_cut(&measured), "confidence {}", measured.confidence);
    }

    /// A textured page scrolling by `dy` inside a static textured header,
    /// footer, and left sidebar, with a blank band inside the page.
    fn page_frames(
        width: usize,
        height: usize,
        dy: i32,
        header: usize,
        footer: usize,
        sidebar: usize,
    ) -> (Vec<u8>, Vec<u8>) {
        fn textured(step: i64, x: usize, y: i64) -> u8 {
            ((x as i64 * step + y * 7).rem_euclid(251)) as u8
        }
        // The page alternates textured rows with two solid bands, so its row
        // means move with the scroll and the translation estimate can find it.
        let page = |x: usize, y: i64| match y.div_euclid(9).rem_euclid(3) {
            0 => textured(13, x, y),
            1 => 40,
            _ => 220,
        };
        let blank = |y: usize| (60..64).contains(&y);
        let mut previous = vec![0u8; width * height];
        let mut current = vec![0u8; width * height];
        for y in 0..height {
            for x in 0..width {
                let value = if x < sidebar {
                    textured(29, x, y as i64)
                } else if y < header {
                    textured(5, x, y as i64)
                } else if y >= footer {
                    textured(31, x, y as i64)
                } else if blank(y) {
                    128
                } else {
                    page(x, y as i64)
                };
                previous[y * width + x] = value;
                current[y * width + x] = if blank(y) || x < sidebar || y < header || y >= footer {
                    value
                } else {
                    page(x, y as i64 - i64::from(dy))
                };
            }
        }
        (previous, current)
    }

    #[test]
    fn the_classified_viewport_excludes_static_header_footer_and_sidebar() {
        let (width, height) = (160usize, 120usize);
        let (previous, current) = page_frames(width, height, -10, 10, 104, 24);
        let measured = estimate_translation(&previous, &current, width, height);
        assert_eq!(measured.dy, -10);
        assert!(!measured.still);
        assert!(!is_cut(&measured), "confidence {}", measured.confidence);
        let viewport = measured.viewport.expect("a classified viewport");
        let (left, top, right, bottom) = (
            f64::from(viewport.0),
            f64::from(viewport.1),
            f64::from(viewport.2),
            f64::from(viewport.3),
        );
        // The static header, footer, and sidebar bound the viewport to within
        // a couple of pixels.
        assert!((top - 10.0).abs() <= 2.0, "top {top}");
        assert!((bottom - 104.0).abs() <= 2.0, "bottom {bottom}");
        assert!((left - 24.0).abs() <= 2.0, "left {left}");
        assert!(right >= width as f64 - 2.0, "right {right}");
        // The blank band inside the page stays inside the viewport.
        assert!(top <= 60.0 && bottom >= 64.0, "blank band clipped");
    }

    #[test]
    fn a_still_step_has_no_classified_viewport() {
        let (previous, current) = page_frames(160, 120, 0, 10, 110, 24);
        let measured = estimate_translation(&previous, &current, 160, 120);
        assert!(measured.still);
        assert!(measured.viewport.is_none());
    }

    fn motion(steps: Vec<MotionStep>) -> ScrollMotion {
        ScrollMotion::from_steps(1.0 / 60.0, steps)
    }

    fn step(shift: (f64, f64)) -> MotionStep {
        MotionStep {
            shift,
            region: Some(rect(0.0, 0.0, 1.0, 1.0)),
            viewport: None,
            page_view: None,
            confidence: 0.9,
            cut: false,
            moving: true,
            still_seconds: 0.0,
        }
    }

    #[test]
    fn displacement_accumulates_and_stops_at_a_cut() {
        let mut cut = step((0.0, -0.01));
        cut.cut = true;
        let steps = vec![
            MotionStep::default(),
            step((0.0, -0.01)),
            step((0.0, -0.02)),
            cut,
            step((0.0, -0.03)),
        ];
        let motion = motion(steps);
        assert!(motion.displacement(0.0, 2.0 / 60.0).is_some());
        assert!(motion.displacement(0.0, 4.0 / 60.0).is_none());
        assert!(motion.displacement(2.0 / 60.0, 4.0 / 60.0).is_none());
        assert!(motion.displacement(3.0 / 60.0, 4.0 / 60.0).is_some());
    }

    #[test]
    fn lead_extension_follows_the_scroll_until_the_rect_leaves_the_frame() {
        let steps = std::iter::once(MotionStep::default())
            .chain(std::iter::repeat(step((0.0, -0.1))).take(120))
            .collect();
        let motion = motion(steps);
        let spans = motion.lead_spans(rect(0.2, 0.6, 0.4, 0.8), 0.0, 3.0, true);
        assert!(!spans.is_empty());
        let last = spans.last().unwrap();
        assert!(last.2.bottom > 0.0 || last.2.top < 1.0);
        // Once the rect is fully above the frame the extension stops.
        assert!(spans.len() < 120);
    }

    #[test]
    fn lead_extension_stops_at_a_cut_and_at_a_still_period() {
        let mut cut = step((0.0, -0.05));
        cut.cut = true;
        let cut_motion = motion(vec![
            MotionStep::default(),
            step((0.0, -0.05)),
            cut,
            step((0.0, -0.05)),
        ]);
        assert!(
            cut_motion
                .lead_spans(rect(0.2, 0.5, 0.4, 0.7), 0.0, 1.0, true)
                .len()
                <= 1
        );

        let mut still = step((0.0, 0.0));
        still.still_seconds = 0.5;
        let still_motion = motion(vec![MotionStep::default(), still]);
        assert!(still_motion
            .lead_spans(rect(0.2, 0.5, 0.4, 0.7), 0.0, 1.0, true)
            .is_empty());
    }

    #[test]
    fn the_scroll_viewport_excludes_the_static_header_and_sidebars() {
        let scrolling = MotionStep {
            shift: (0.0, -0.02),
            region: Some(rect(0.1, 0.2, 0.9, 0.95)),
            viewport: None,
            page_view: None,
            confidence: 0.9,
            cut: false,
            moving: true,
            still_seconds: 0.0,
        };
        let mut steps = vec![MotionStep::default()];
        steps.extend(std::iter::repeat(MotionStep::default()).take(60));
        steps.extend(std::iter::repeat(scrolling).take(30));
        let scroller = motion(steps);
        // Inside the scroll run the viewport is the changed area plus margin.
        let viewport = scroller
            .viewport_at(70.0 / 60.0)
            .expect("a scrolling viewport");
        assert!((viewport.left - (0.1 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.top - (0.2 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.right - (0.9 + VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.bottom - (0.95 + VIEWPORT_MARGIN)).abs() < 1e-9);
        // A hold with no scroll in reach leaves the frame as it is.
        assert!(scroller.viewport_at(0.0).is_none());

        // A single-frame jump scroll still defines the viewport around it, so
        // a mask riding the jump is trimmed to the page that moved.
        let jump = motion(vec![
            MotionStep::default(),
            MotionStep::default(),
            MotionStep {
                shift: (0.0, -0.2),
                region: Some(rect(0.2, 0.1, 0.8, 0.9)),
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            },
            MotionStep::default(),
        ]);
        let jumped = jump.viewport_at(3.0 / 60.0).expect("a jump viewport");
        assert!((jumped.top - (0.1 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((jumped.bottom - (0.9 + VIEWPORT_MARGIN)).abs() < 1e-9);
    }

    #[test]
    fn the_viewport_run_prefers_classified_viewports_over_changed_pixels() {
        let mut classified = step((0.0, -0.02));
        classified.viewport = Some(rect(0.25, 0.2, 0.8, 0.8));
        let motion = motion(vec![MotionStep::default(), classified, classified]);
        // The changed-pixel box of each step spans the frame, but the run's
        // classified viewport is what bounds the page.
        let viewport = motion
            .viewport_at(2.0 / 60.0)
            .expect("a classified viewport");
        assert!((viewport.left - (0.25 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.top - (0.2 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.right - (0.8 + VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((viewport.bottom - (0.8 + VIEWPORT_MARGIN)).abs() < 1e-9);
    }

    #[test]
    fn a_cut_ends_the_scroll_viewport_run() {
        let mut cut = step((0.0, -0.02));
        cut.cut = true;
        let mut before = step((0.0, -0.02));
        before.region = Some(rect(0.1, 0.2, 0.9, 0.95));
        let mut after = step((0.0, -0.02));
        after.region = Some(rect(0.0, 0.4, 0.8, 0.95));
        let mut steps = vec![MotionStep::default()];
        steps.extend(std::iter::repeat(before).take(30));
        steps.push(cut);
        steps.extend(std::iter::repeat(after).take(30));
        let motion = motion(steps);
        let before_viewport = motion
            .viewport_at(15.0 / 60.0)
            .expect("a viewport before the cut");
        assert!((before_viewport.left - (0.1 - VIEWPORT_MARGIN)).abs() < 1e-9);
        assert!((before_viewport.right - (0.9 + VIEWPORT_MARGIN)).abs() < 1e-9);
        // The run on the far side of the cut starts at that side's own
        // changed area, not the other side's.
        let after_viewport = motion
            .viewport_at(46.0 / 60.0)
            .expect("a viewport after the cut");
        assert!((after_viewport.left - 0.0).abs() < 1e-9);
    }

    #[test]
    fn the_union_of_both_ends_covers_each_propagation() {
        let steps = vec![
            MotionStep::default(),
            step((0.0, -0.02)),
            step((0.0, -0.02)),
            step((0.0, -0.02)),
        ];
        let motion = motion(steps);
        let first = rect(0.2, 0.6, 0.4, 0.8);
        let last = rect(0.2, 0.4, 0.4, 0.6);
        let at_end = motion.propagate(first, 0.0, 3.0 / 60.0).unwrap();
        let backward = motion.propagate(last, 3.0 / 60.0, 3.0 / 60.0).unwrap();
        let union = bounding_union(at_end, backward);
        assert!(union.top <= at_end.top && union.top <= backward.top);
        assert!(union.bottom >= at_end.bottom && union.bottom >= backward.bottom);
    }

    #[test]
    fn a_text_lead_rides_the_scroll_past_an_unrelated_edge_region() {
        let mut steps = vec![MotionStep::default()];
        // A uniform fast scroll only changes the newly exposed edge strip.
        steps.extend(
            std::iter::repeat(MotionStep {
                shift: (0.0, -0.01),
                region: Some(rect(0.0, 0.95, 1.0, 1.0)),
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            })
            .take(60),
        );
        let motion = motion(steps);
        let value = rect(0.2, 0.6, 0.4, 0.8);
        let time = 1.0;
        // The face extension stops at once because the region never meets it.
        assert!(motion.lead_spans(value, time, 2.0, false).is_empty());
        // A text track rides the scroll for two 0.1 s sample intervals.
        let spans = motion.lead_spans_unregioned(value, time, 2.0, false, 0.5);
        assert_eq!(spans.len(), 12);
        assert!(spans.last().unwrap().2.bottom > value.bottom);
    }
}
