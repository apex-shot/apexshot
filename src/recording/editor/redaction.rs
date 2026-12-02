//! Source-time masks applied to video exports.

use crate::capture::editor::color::{MAX_OBFUSCATE_AMOUNT, MIN_OBFUSCATE_AMOUNT};
use crate::i18n::{t, tfmt};

mod motion;
mod scanner;
mod sensitive;
mod text_scan;

pub(crate) use scanner::scan_redactions;

/// How a redaction mask was created.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactionKind {
    /// A mask produced by face detection.
    Face,
    /// A mask produced by private-text detection.
    Text,
    /// A mask placed by the user.
    Manual,
}

/// Which mask kinds the Redact sidebar lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RedactionKindFilter {
    #[default]
    All,
    Face,
    Text,
    Manual,
}

impl RedactionKindFilter {
    /// The mask kind this filter shows, `None` for All.
    pub(crate) fn kind(self) -> Option<RedactionKind> {
        match self {
            Self::All => None,
            Self::Face => Some(RedactionKind::Face),
            Self::Text => Some(RedactionKind::Text),
            Self::Manual => Some(RedactionKind::Manual),
        }
    }

    /// Whether a mask of `kind` belongs in the filtered list.
    pub(crate) fn includes(self, kind: RedactionKind) -> bool {
        self.kind().map_or(true, |wanted| wanted == kind)
    }
}

/// How a mask conceals the pixels underneath it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactionStyle {
    /// Mosaic blocks sized by the look's strength.
    #[default]
    Pixelate,
    /// The image editor's multi-pass box blur, sized by the look's strength.
    Blur,
    /// An opaque black cover.
    Solid,
}

/// The appearance shared by every redaction mask in a project.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RedactionLook {
    pub style: RedactionStyle,
    /// Concealment strength in `0.0..=1.0`. Larger blocks and blur radii make
    /// recovery harder; the default is deliberately mid-range.
    pub strength: f64,
}

impl Default for RedactionLook {
    fn default() -> Self {
        Self {
            style: RedactionStyle::Pixelate,
            strength: 0.5,
        }
    }
}

impl RedactionLook {
    /// Strength clamped to the documented range, with a finite fallback so a
    /// damaged project file cannot produce a NaN filter argument.
    fn clamped_strength(self) -> f64 {
        if self.strength.is_finite() {
            self.strength.clamp(0.0, 1.0)
        } else {
            Self::default().strength
        }
    }

    /// Mosaic block edge as a fraction of the source frame width. At the
    /// default strength this is about 14 px on a 1920-wide source, matching
    /// the image editor's default censor block.
    pub fn block_fraction(self) -> f64 {
        0.002 + 0.011 * self.clamped_strength()
    }

    /// The image editor's obfuscate amount (`1..=25`) this look maps to. The
    /// strength slider spans that range evenly, so the preview, the exporter,
    /// and the image editor's blur all read the same value.
    pub fn blur_amount(self) -> f64 {
        MIN_OBFUSCATE_AMOUNT
            + (MAX_OBFUSCATE_AMOUNT - MIN_OBFUSCATE_AMOUNT) * self.clamped_strength()
    }
}

/// The detectors a scan runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanTargets {
    pub faces: bool,
    pub text: bool,
}

/// The kinds of a scan request whose scan has not finished yet, `None` when
/// every requested kind is already scanned and its masks can be reused.
pub(crate) fn remaining_scan_targets(
    targets: ScanTargets,
    scanned: ScanTargets,
) -> Option<ScanTargets> {
    let remaining = ScanTargets {
        faces: targets.faces && !scanned.faces,
        text: targets.text && !scanned.text,
    };
    (remaining.faces || remaining.text).then_some(remaining)
}

/// One detection reported while a scan runs. `time` is source seconds and
/// `rect` is normalized to `0..=1` of the source frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanHit {
    pub time: f64,
    pub kind: RedactionKind,
    pub rect: RedactionRect,
}

/// Distinct tracked objects a scan has confirmed so far. Unlike the raw hit
/// stream, a value followed across samples counts once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScanCounts {
    pub faces: usize,
    pub texts: usize,
}

/// The outcome of a redaction scan. A detector can fail without losing what
/// the other one found, so the masks stay usable and `warning` carries the
/// non-fatal failure for the panel to show.
pub(crate) struct ScanReport {
    pub masks: Vec<RedactionMask>,
    pub warning: Option<String>,
}

/// A frame the scanner analysed, handed to the preview so a scan shows the
/// footage actually being read instead of a decorative sweep.
#[derive(Clone, Debug)]
pub(crate) struct ScanFrame {
    /// Source time of the frame, in seconds.
    pub time: f64,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGB8, `width * height * 3` bytes, already dimmed and
    /// desaturated for the scan display.
    pub rgb: std::sync::Arc<[u8]>,
    /// Detections on this frame, normalized to the source frame.
    pub boxes: Vec<(RedactionKind, RedactionRect)>,
    /// Distinct confirmed objects the scan has found up to this frame.
    pub counts: ScanCounts,
}

/// How a finished scan ended, so the preview can play its done or cancel
/// cross-fade from the last scan frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanEnd {
    pub at: std::time::Instant,
    pub cancelled: bool,
}

/// Widest frame published to the preview's scan display.
pub(crate) const SCAN_FRAME_MAX_WIDTH: u32 = 640;
/// Brightness multiplier applied to a published scan frame: a gentle dim so it
/// reads as footage being analysed, not a different video.
const SCAN_FRAME_BRIGHTNESS: f64 = 0.85;
/// Saturation kept after lightly desaturating a published scan frame.
const SCAN_FRAME_SATURATION: f64 = 0.70;
/// Most scan frames published per second.
pub(crate) const SCAN_FRAME_MAX_FPS: f64 = 12.0;
/// How far the face pass may run ahead of the text pass, in video seconds.
pub(crate) const SCAN_PASS_LEAD_SECONDS: f64 = 0.5;
/// Text hits this close to a published face frame are drawn on it.
pub(crate) const SCAN_TEXT_ATTACH_SECONDS: f64 = 0.25;
/// Minimum overlap for a box to read as the same one on the next frame.
pub(crate) const SCAN_BOX_MATCH_OVERLAP: f64 = 0.30;
/// How long the done moment holds the last scan frame for its final lock.
pub(crate) const SCAN_DONE_HOLD_SECONDS: f64 = 0.25;
/// How long the scan frame then cross-fades back to the live frame.
pub(crate) const SCAN_DONE_FADE_SECONDS: f64 = 0.25;

/// Whether the face pass at `face_time` is within the allowed lead of the
/// text pass's scanned-up-to time.
pub(crate) fn face_pass_may_advance(face_time: f64, text_time: f64) -> bool {
    face_time <= text_time + SCAN_PASS_LEAD_SECONDS + 1e-9
}

/// Whether the face pass must block at `face_time`: it is more than the
/// allowed lead ahead of the text pass and the scan is still running. A
/// finished text pass or a cancelled scan never blocks.
pub(crate) fn face_pass_should_wait(
    face_time: f64,
    text_time: f64,
    text_done: bool,
    cancelled: bool,
) -> bool {
    !cancelled && !text_done && !face_pass_may_advance(face_time, text_time)
}

/// Combined scan progress: the moment both passes have reached. With one pass
/// disabled it is that pass's own fraction.
pub(crate) fn combined_scan_fraction(face: Option<f64>, text: Option<f64>) -> f64 {
    let combined = match (face, text) {
        (Some(face), Some(text)) => face.min(text),
        (Some(face), None) => face,
        (None, Some(text)) => text,
        (None, None) => 0.0,
    };
    combined.clamp(0.0, 1.0)
}

/// Intersection over union for two normalized rectangles.
pub(crate) fn redaction_rect_overlap(a: RedactionRect, b: RedactionRect) -> f64 {
    let left = a.left.max(b.left);
    let top = a.top.max(b.top);
    let right = a.right.min(b.right);
    let bottom = a.bottom.min(b.bottom);
    let intersection = (right - left).max(0.0) * (bottom - top).max(0.0);
    let area_a = (a.right - a.left).max(0.0) * (a.bottom - a.top).max(0.0);
    let area_b = (b.right - b.left).max(0.0) * (b.bottom - b.top).max(0.0);
    let union = area_a + area_b - intersection;
    if union > 0.0 {
        intersection / union
    } else {
        0.0
    }
}

/// For each box on the next frame, the index of the box it continues on the
/// previous frame, or `None` when it is a new box. A box continues when it has
/// the same kind and overlaps a previous box by at least
/// [`SCAN_BOX_MATCH_OVERLAP`]; each previous box is claimed at most once.
pub(crate) fn match_scan_boxes(
    previous: &[(RedactionKind, RedactionRect)],
    next: &[(RedactionKind, RedactionRect)],
) -> Vec<Option<usize>> {
    let mut claimed = vec![false; previous.len()];
    let mut matches = Vec::with_capacity(next.len());
    for (kind, rect) in next {
        let mut best: Option<(usize, f64)> = None;
        for (index, (previous_kind, previous_rect)) in previous.iter().enumerate() {
            if claimed[index] || previous_kind != kind {
                continue;
            }
            let overlap = redaction_rect_overlap(*rect, *previous_rect);
            if overlap + 1e-9 < SCAN_BOX_MATCH_OVERLAP {
                continue;
            }
            if best.map_or(true, |(_, best_overlap)| overlap > best_overlap) {
                best = Some((index, overlap));
            }
        }
        match best {
            Some((index, _)) => {
                claimed[index] = true;
                matches.push(Some(index));
            }
            None => matches.push(None),
        }
    }
    matches
}

/// The size a source frame is published at: at most
/// [`SCAN_FRAME_MAX_WIDTH`] wide, aspect preserved.
pub(crate) fn scan_frame_dimensions(width: u32, height: u32) -> (u32, u32) {
    if width <= SCAN_FRAME_MAX_WIDTH {
        return (width.max(1), height.max(1));
    }
    let out_w = SCAN_FRAME_MAX_WIDTH;
    let out_h = (u64::from(height) * u64::from(out_w) / u64::from(width.max(1))).max(1) as u32;
    (out_w, out_h)
}

/// Downscale one analysed RGB frame for the preview, dimming and desaturating
/// it so the scan reads as footage under review rather than a second video.
pub(crate) fn build_scan_frame(
    rgb: &[u8],
    width: u32,
    height: u32,
    time: f64,
    boxes: Vec<(RedactionKind, RedactionRect)>,
    counts: ScanCounts,
) -> Option<ScanFrame> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = width as usize * height as usize * 3;
    if rgb.len() < expected {
        return None;
    }
    let (out_w, out_h) = scan_frame_dimensions(width, height);
    let mut out = Vec::with_capacity(out_w as usize * out_h as usize * 3);
    for y in 0..out_h {
        let source_y = (u64::from(y) * u64::from(height) / u64::from(out_h)) as usize;
        let row = source_y * width as usize * 3;
        for x in 0..out_w {
            let source_x = (u64::from(x) * u64::from(width) / u64::from(out_w)) as usize;
            let index = row + source_x * 3;
            let r = f64::from(rgb[index]);
            let g = f64::from(rgb[index + 1]);
            let b = f64::from(rgb[index + 2]);
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let tone = |channel: f64| {
                ((luma + (channel - luma) * SCAN_FRAME_SATURATION) * SCAN_FRAME_BRIGHTNESS)
                    .clamp(0.0, 255.0) as u8
            };
            out.push(tone(r));
            out.push(tone(g));
            out.push(tone(b));
        }
    }
    Some(ScanFrame {
        time,
        width: out_w,
        height: out_h,
        rgb: std::sync::Arc::from(out.into_boxed_slice()),
        boxes,
        counts,
    })
}

/// A source time for the scan readout: `0:12.4`.
pub(crate) fn scan_readout_time(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let minutes = tenths / 600;
    let secs = (tenths / 10) % 60;
    format!("{minutes}:{secs:02}.{}", tenths % 10)
}

/// The kinds being scanned and how many hits each has found, as the readout's
/// second line: `14 faces · 2 texts`.
pub(crate) fn scan_found_label(targets: ScanTargets, found: (usize, usize)) -> String {
    let mut parts = Vec::new();
    if targets.faces {
        parts.push(group_kind_count(found.0, "face", "faces"));
    }
    if targets.text {
        parts.push(group_kind_count(found.1, "text", "texts"));
    }
    parts.join(" · ")
}

/// A normalized rectangle in source-video coordinates.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RedactionRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// One half-open source-time interval covered by a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RedactionSpan {
    pub start: f64,
    pub end: f64,
    pub rect: RedactionRect,
}

/// A redaction mask made of ordered, non-overlapping source-time spans.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RedactionMask {
    pub kind: RedactionKind,
    pub spans: Vec<RedactionSpan>,
}

impl RedactionRect {
    pub(crate) fn from_corners(a: (f64, f64), b: (f64, f64)) -> Option<Self> {
        if ![a.0, a.1, b.0, b.1].into_iter().all(f64::is_finite) {
            return None;
        }
        let rect = Self {
            left: a.0.min(b.0).clamp(0., 1.),
            top: a.1.min(b.1).clamp(0., 1.),
            right: a.0.max(b.0).clamp(0., 1.),
            bottom: a.1.max(b.1).clamp(0., 1.),
        };
        rect.is_valid().then_some(rect)
    }

    fn is_valid(self) -> bool {
        (0. ..=1.).contains(&self.left)
            && (0. ..=1.).contains(&self.right)
            && (0. ..=1.).contains(&self.top)
            && (0. ..=1.).contains(&self.bottom)
            && self.left < self.right
            && self.top < self.bottom
    }
}

impl RedactionMask {
    /// Span boundaries are frame times computed by multiplication in one place
    /// (`frame_ceil`/`frame_floor`) and by division in another (the scan and
    /// export frame clocks), so the two can differ by one ulp. Without a
    /// tolerance a query at a shared boundary selects the outgoing span, or no
    /// span at all, and the mask looks one frame stale or missing. A
    /// nanosecond is far below any frame time yet covers the representation
    /// gap.
    const BOUNDARY_EPSILON: f64 = 1e-9;

    pub(crate) fn rect_at(&self, time: f64) -> Option<RedactionRect> {
        let query = time + Self::BOUNDARY_EPSILON;
        let i = self.spans.partition_point(|span| span.end <= query);
        let next = self.spans.get(i);
        let previous = i.checked_sub(1).and_then(|index| self.spans.get(index));
        // A frame time can land exactly on the boundary between two spans of
        // one mask whose rects differ: a track fragment ended and another
        // began, or a still tail and a fresh detection disagree. The face on
        // that frame can be under either rect, so cover both at the boundary.
        // Picking one alone is what left faces exposed whenever the two
        // fragments disagreed.
        if let (Some(previous), Some(next)) = (previous, next) {
            if (previous.end - time).abs() <= Self::BOUNDARY_EPSILON {
                return Some(RedactionRect {
                    left: previous.rect.left.min(next.rect.left),
                    top: previous.rect.top.min(next.rect.top),
                    right: previous.rect.right.max(next.rect.right),
                    bottom: previous.rect.bottom.max(next.rect.bottom),
                });
            }
        }
        if let Some(next) = next {
            if next.start <= query && query < next.end {
                return Some(next.rect);
            }
        }
        None
    }

    pub(crate) fn intersects(&self, start: f64, end: f64) -> bool {
        self.spans
            .get(self.spans.partition_point(|span| span.end <= start))
            .is_some_and(|span| span.start < end)
    }

    fn is_valid(&self) -> bool {
        !self.spans.is_empty()
            && self.spans.iter().all(|s| {
                s.start.is_finite()
                    && s.start >= 0.
                    && s.end.is_finite()
                    && s.start < s.end
                    && s.rect.is_valid()
            })
            && self
                .spans
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start)
    }
}

/// Which edge of a mask a timeline drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaskEdge {
    Start,
    End,
}

/// The spans a mask has after `edge` is dragged to `source_t`, clamped so the
/// mask keeps at least `min_length` seconds.
///
/// A manual mask follows the drag on its single span. An automatic mask only
/// exists where a detector found something, so the new boundary clips the span
/// it lands in and drops every span left outside the new range; it cannot be
/// stretched beyond the footage it was found on.
///
/// `None` when the drag would not change the mask, would leave no spans, or
/// would produce an invalid mask.
pub(crate) fn trim_redaction_mask(
    mask: &RedactionMask,
    edge: MaskEdge,
    source_t: f64,
    min_length: f64,
) -> Option<Vec<RedactionSpan>> {
    if !source_t.is_finite() {
        return None;
    }
    let first = mask.spans.first()?;
    let last = mask.spans.last()?;
    // A frame at 240 fps is still 4 ms; never let a bad rate collapse the
    // clamp and produce a zero-length span.
    let min_length = if min_length.is_finite() && min_length > 0.0 {
        min_length.max(1e-3)
    } else {
        1e-3
    };
    if mask.kind == RedactionKind::Manual {
        let start = first.start;
        let end = last.end;
        let (start, end) = match edge {
            MaskEdge::Start => {
                // Never below the existing start, or a mask shorter than the
                // minimum would be dragged left by a rightward gesture.
                let upper = (end - min_length).max(first.start);
                (source_t.clamp(0.0, upper), end)
            }
            MaskEdge::End => {
                let lower = (start + min_length).min(last.end);
                (start, source_t.max(lower))
            }
        };
        if (start - first.start).abs() < 1e-9 && (end - last.end).abs() < 1e-9 {
            return None;
        }
        return Some(vec![RedactionSpan {
            start,
            end,
            rect: first.rect,
        }]);
    }

    let mut spans = Vec::with_capacity(mask.spans.len());
    match edge {
        MaskEdge::Start => {
            let new_start = source_t.clamp(0.0, (last.end - min_length).max(first.start));
            for span in &mask.spans {
                if span.end <= new_start + 1e-9 {
                    continue;
                }
                let start = span.start.max(new_start);
                if start < span.end {
                    spans.push(RedactionSpan {
                        start,
                        end: span.end,
                        rect: span.rect,
                    });
                }
            }
        }
        MaskEdge::End => {
            let new_end = source_t.max(first.start + min_length);
            for span in &mask.spans {
                if span.start >= new_end - 1e-9 {
                    continue;
                }
                let end = span.end.min(new_end);
                if span.start < end {
                    spans.push(RedactionSpan {
                        start: span.start,
                        end,
                        rect: span.rect,
                    });
                }
            }
        }
    }
    let trimmed = RedactionMask {
        kind: mask.kind,
        spans,
    };
    if trimmed.spans.is_empty() || !trimmed.is_valid() || trimmed == *mask {
        return None;
    }
    Some(trimmed.spans)
}

/// The largest composition-time gap between two active ranges that still
/// reads as one time group on the Redact lane.
pub(crate) const REDACTION_GROUP_GAP_SECONDS: f64 = 0.3;
/// A merged range longer than this is split at its quietest point, so a page
/// with faces present almost continuously still yields editable groups.
const REDACTION_GROUP_MAX_SECONDS: f64 = 4.0;
/// A split never leaves a group shorter than this at its start.
const REDACTION_GROUP_MIN_SECONDS: f64 = 1.0;
/// Step at which a long range's active-mask count is sampled.
const REDACTION_GROUP_SAMPLE_SECONDS: f64 = 0.1;
/// A start or end this close to a sample counts as turnover there.
const REDACTION_GROUP_TURNOVER_SECONDS: f64 = 0.1;

/// One time group on the Redact lane: a composition-time range where at least
/// one mask is active. Ranges closer than [`REDACTION_GROUP_GAP_SECONDS`] are
/// merged, and merged ranges longer than [`REDACTION_GROUP_MAX_SECONDS`] are
/// split at their quietest turnover points. Ranges are composition time, the
/// projection the lane draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RedactionGroup {
    pub start: f64,
    pub end: f64,
    /// Model indices of the masks active in the group, in the order the sweep
    /// met them. A mask spanning a split appears in each group it overlaps.
    pub masks: Vec<usize>,
    pub faces: usize,
    pub texts: usize,
    pub manuals: usize,
}

/// Kinds in the order ties are broken when a group names its majority and
/// minority hues.
const GROUP_KIND_ORDER: [RedactionKind; 3] = [
    RedactionKind::Face,
    RedactionKind::Text,
    RedactionKind::Manual,
];

impl RedactionGroup {
    pub(crate) fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    pub(crate) fn count(&self, kind: RedactionKind) -> usize {
        match kind {
            RedactionKind::Face => self.faces,
            RedactionKind::Text => self.texts,
            RedactionKind::Manual => self.manuals,
        }
    }

    /// The kind that supplies the pill's body hue: the most frequent one,
    /// with face over text over manual on a tie.
    pub(crate) fn majority_kind(&self) -> Option<RedactionKind> {
        let mut best: Option<(RedactionKind, usize)> = None;
        for kind in GROUP_KIND_ORDER {
            let count = self.count(kind);
            if count == 0 {
                continue;
            }
            if best.map_or(true, |(_, best_count)| count > best_count) {
                best = Some((kind, count));
            }
        }
        best.map(|(kind, _)| kind)
    }

    /// The hue drawn as a stripe along a mixed pill's bottom edge, when the
    /// group holds a second kind.
    pub(crate) fn minority_kind(&self) -> Option<RedactionKind> {
        let majority = self.majority_kind()?;
        let mut best: Option<(RedactionKind, usize)> = None;
        for kind in GROUP_KIND_ORDER {
            if kind == majority {
                continue;
            }
            let count = self.count(kind);
            if count == 0 {
                continue;
            }
            if best.map_or(true, |(_, best_count)| count > best_count) {
                best = Some((kind, count));
            }
        }
        best.map(|(kind, _)| kind)
    }

    /// Whether this group is the one selected by a `(start, end)` pair.
    pub(crate) fn matches(&self, start: f64, end: f64) -> bool {
        (self.start - start).abs() < 1e-6 && (self.end - end).abs() < 1e-6
    }
}

/// Group active ranges by composition time. A range is `(mask, kind, start,
/// end)`; `mask` is `None` for a live scan bar that has not become a mask yet.
/// The ranges must already be in composition time, but need not be sorted.
pub(crate) fn group_redaction_ranges(
    ranges: &[(Option<usize>, RedactionKind, f64, f64)],
) -> Vec<RedactionGroup> {
    let mut sorted: Vec<_> = ranges
        .iter()
        .copied()
        .filter(|(_, _, start, end)| start.is_finite() && end.is_finite() && start < end)
        .collect();
    sorted.sort_by(|a, b| {
        a.2.total_cmp(&b.2).then_with(|| {
            a.3.total_cmp(&b.3)
                .then_with(|| a.0.unwrap_or(usize::MAX).cmp(&b.0.unwrap_or(usize::MAX)))
        })
    });

    let mut merged = Vec::new();
    let mut current: Option<RedactionGroup> = None;
    for &(mask, kind, start, end) in &sorted {
        match current.as_mut() {
            Some(group) if start < group.end + REDACTION_GROUP_GAP_SECONDS => {
                group.end = group.end.max(end);
                add_group_member(group, mask, kind);
            }
            _ => {
                if let Some(group) = current.take() {
                    merged.push(group);
                }
                let mut group = RedactionGroup {
                    start,
                    end,
                    ..Default::default()
                };
                add_group_member(&mut group, mask, kind);
                current = Some(group);
            }
        }
    }
    if let Some(group) = current {
        merged.push(group);
    }

    // A page scrolling under a steady detection stream can stay active for
    // tens of seconds. Split those ranges at their quietest turnover points so
    // one scan still yields groups a person can edit.
    let mut groups = Vec::new();
    for group in &merged {
        split_long_group(group, &sorted, &mut groups);
    }
    groups
}

/// Split one merged range longer than the cap into subranges at its quietest
/// points. A mask spanning a split belongs to every subrange it overlaps.
fn split_long_group(
    group: &RedactionGroup,
    ranges: &[(Option<usize>, RedactionKind, f64, f64)],
    out: &mut Vec<RedactionGroup>,
) {
    if group.end - group.start <= REDACTION_GROUP_MAX_SECONDS + 1e-9 {
        out.push(group.clone());
        return;
    }

    let mut boundaries = vec![group.start];
    let mut start = group.start;
    while group.end - start > REDACTION_GROUP_MAX_SECONDS + 1e-9 {
        let window_start = start + REDACTION_GROUP_MIN_SECONDS;
        let window_end = (start + REDACTION_GROUP_MAX_SECONDS).min(group.end);
        if window_end <= window_start + 1e-9 {
            break;
        }
        let split = quietest_split(group.start, window_start, window_end, ranges);
        if split <= start + 1e-9 || split >= group.end - 1e-9 {
            break;
        }
        boundaries.push(split);
        start = split;
    }
    boundaries.push(group.end);

    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if end - start <= 1e-9 {
            continue;
        }
        let mut subgroup = RedactionGroup {
            start,
            end,
            ..Default::default()
        };
        for &(mask, kind, range_start, range_end) in ranges {
            if range_end > start + 1e-9 && range_start < end - 1e-9 {
                add_group_member(&mut subgroup, mask, kind);
            }
        }
        if subgroup.masks.is_empty() && subgroup.faces + subgroup.texts + subgroup.manuals == 0 {
            continue;
        }
        out.push(subgroup);
    }
}

/// The sample in `window_start..=window_end` with the fewest active masks.
/// Ties go to the most mask starts and ends within the turnover window, then
/// to the earliest sample.
fn quietest_split(
    anchor: f64,
    window_start: f64,
    window_end: f64,
    ranges: &[(Option<usize>, RedactionKind, f64, f64)],
) -> f64 {
    let first = (((window_start - anchor) / REDACTION_GROUP_SAMPLE_SECONDS) - 1e-9).ceil() as i64;
    let last = (((window_end - anchor) / REDACTION_GROUP_SAMPLE_SECONDS) + 1e-9).floor() as i64;
    let mut best = window_end;
    let mut best_count = usize::MAX;
    let mut best_turnover = 0usize;
    let mut found = false;
    let mut seen = Vec::new();
    for step in first..=last {
        let sample = anchor + step as f64 * REDACTION_GROUP_SAMPLE_SECONDS;
        if sample < window_start - 1e-9 || sample > window_end + 1e-9 {
            continue;
        }
        let count = active_mask_count(ranges, sample, &mut seen);
        let turnover = turnover_count(ranges, sample, &mut seen);
        // Strict comparisons keep the earliest sample on a full tie.
        if !found || count < best_count || (count == best_count && turnover > best_turnover) {
            best = sample;
            best_count = count;
            best_turnover = turnover;
            found = true;
        }
    }
    // No mask starts or ends anywhere in the window: there is no natural
    // seam, so take the longest group rather than a one-second sliver.
    if best_turnover == 0 {
        return window_end;
    }
    best
}

/// How many masks are active at `time`. A mask counts once however many spans
/// it has there; each live scan bar counts on its own. `seen` is scratch space
/// so a sweep of samples does not allocate per sample.
fn active_mask_count(
    ranges: &[(Option<usize>, RedactionKind, f64, f64)],
    time: f64,
    seen: &mut Vec<usize>,
) -> usize {
    seen.clear();
    let mut live = 0usize;
    for &(mask, _, start, end) in ranges {
        if start <= time && time < end {
            match mask {
                Some(index) => {
                    if !seen.contains(&index) {
                        seen.push(index);
                    }
                }
                None => live += 1,
            }
        }
    }
    seen.len() + live
}

/// How many masks start or end within the turnover window around `time`.
fn turnover_count(
    ranges: &[(Option<usize>, RedactionKind, f64, f64)],
    time: f64,
    seen: &mut Vec<usize>,
) -> usize {
    seen.clear();
    let mut live = 0usize;
    for &(mask, _, start, end) in ranges {
        let near_start = (start - time).abs() <= REDACTION_GROUP_TURNOVER_SECONDS + 1e-9;
        let near_end = (end - time).abs() <= REDACTION_GROUP_TURNOVER_SECONDS + 1e-9;
        if !near_start && !near_end {
            continue;
        }
        match mask {
            Some(index) => {
                if !seen.contains(&index) {
                    seen.push(index);
                }
            }
            None => live += 1,
        }
    }
    seen.len() + live
}

fn add_group_member(group: &mut RedactionGroup, mask: Option<usize>, kind: RedactionKind) {
    if let Some(mask) = mask {
        if group.masks.contains(&mask) {
            return;
        }
        group.masks.push(mask);
    }
    match kind {
        RedactionKind::Face => group.faces += 1,
        RedactionKind::Text => group.texts += 1,
        RedactionKind::Manual => group.manuals += 1,
    }
}

/// A group's kind counts as the lane and the sidebar phrase them: "6 faces",
/// "2 texts", "4 faces, 1 text".
pub(crate) fn redaction_group_kind_phrase(group: &RedactionGroup) -> String {
    let mut parts = Vec::new();
    if group.faces > 0 {
        parts.push(group_kind_count(group.faces, "face", "faces"));
    }
    if group.texts > 0 {
        parts.push(group_kind_count(group.texts, "text", "texts"));
    }
    if group.manuals > 0 {
        parts.push(group_kind_count(group.manuals, "mask", "masks"));
    }
    parts.join(", ")
}

fn group_kind_count(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        tfmt("1 {kind}", &[("kind", &t(singular))])
    } else {
        let count = count.to_string();
        tfmt("{count} {kind}", &[("count", &count), ("kind", &t(plural))])
    }
}

/// A group's length as the lane labels it: "2.1 s".
pub(crate) fn redaction_group_duration_label(duration: f64) -> String {
    let seconds = format!("{:.1}", duration.max(0.0));
    tfmt("{seconds} s", &[("seconds", &seconds)])
}

/// A composition time as the group header shows it: `0:04.2`.
pub(crate) fn redaction_group_timecode(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let minutes = tenths / 600;
    let seconds = (tenths / 10) % 60;
    format!("{minutes}:{seconds:02}.{}", tenths % 10)
}

/// Runtime state for the redaction inspector. This is editing-session state
/// only; serialized masks live in `VideoEditState::redactions`.
#[derive(Clone, Debug)]
pub(crate) struct RedactionSession {
    pub selected: Option<usize>,
    /// Composition-time range of the selected lane group, `None` when the
    /// sidebar shows every mask.
    pub selected_group: Option<(f64, f64)>,
    /// Mask kinds the sidebar lists; combines with `selected_group`.
    pub mask_filter: RedactionKindFilter,
    pub drawing: bool,
    pub scan: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub revision: u64,
    pub notice: Option<RedactionNotice>,
    /// Identity of the source document this panel session belongs to.
    pub source: std::sync::Arc<()>,
    /// Detectors of the scan in flight, `None` when no scan is running.
    pub scan_targets: Option<ScanTargets>,
    /// Detectors the scan in flight was asked for, which may be wider than
    /// `scan_targets` when the rest of the request was already scanned. Drives
    /// the busy card so it matches the choice the user made.
    pub scan_requested: Option<ScanTargets>,
    /// Detectors whose scan has finished in this session, so a repeat request
    /// reuses their masks instead of scanning the video again.
    pub scanned: ScanTargets,
    /// Combined progress of the scan in flight, `0..=1`.
    pub scan_fraction: f64,
    /// Hits accumulated by the scan in flight; cleared when a scan starts.
    pub scan_hits: Vec<ScanHit>,
    /// The latest frame the scanner analysed, for the preview's scan display.
    pub scan_frame: Option<ScanFrame>,
    /// Running `(faces, texts)` hit count found by the scan in flight.
    pub scan_found: (usize, usize),
    /// How the last scan ended and when, for the preview's done/cancel fade.
    pub scan_end: Option<ScanEnd>,
    /// When the UI applied a scan result, driving the preview's reveal.
    pub revealed_at: Option<std::time::Instant>,
    previous: Option<RedactionSnapshot>,
}

/// Masks, look, and finished scans captured before a redaction edit, so undo
/// restores all three.
#[derive(Clone, Debug)]
struct RedactionSnapshot {
    masks: Vec<RedactionMask>,
    look: RedactionLook,
    /// Undoing a scan makes its kinds unscanned again, so the next request for
    /// them runs the scan instead of reusing masks the user just discarded.
    scanned: ScanTargets,
}

/// The redaction panel's latest scan outcome.
#[derive(Clone, Debug)]
pub(crate) enum RedactionNotice {
    Cancelled,
    Empty,
    Ready,
    ReadyWithWarning(String),
    Failed(String),
}

impl Default for RedactionSession {
    fn default() -> Self {
        Self {
            selected: None,
            selected_group: None,
            mask_filter: RedactionKindFilter::All,
            drawing: false,
            scan: None,
            revision: 0,
            notice: None,
            source: std::sync::Arc::new(()),
            scan_targets: None,
            scan_requested: None,
            scanned: ScanTargets::default(),
            scan_fraction: 0.0,
            scan_hits: Vec::new(),
            scan_frame: None,
            scan_found: (0, 0),
            scan_end: None,
            revealed_at: None,
            previous: None,
        }
    }
}

impl RedactionSession {
    pub fn cancel_scan(&mut self) {
        let was_running = self.scan.is_some() || self.scan_targets.is_some();
        if let Some(cancel) = self.scan.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if was_running && self.scan_end.is_none() {
            self.scan_end = Some(ScanEnd {
                at: std::time::Instant::now(),
                cancelled: true,
            });
        }
    }

    pub fn can_undo(&self) -> bool {
        self.previous.is_some()
    }
}

impl super::model::VideoEditState {
    pub(crate) fn record_redaction_edit(&mut self) {
        self.redact.previous = Some(RedactionSnapshot {
            masks: self.redactions.clone(),
            look: self.redaction_look,
            scanned: self.redact.scanned,
        });
        self.redact.revision = self.redact.revision.wrapping_add(1);
    }

    pub(crate) fn undo_redaction_edit(&mut self) {
        if let Some(previous) = self.redact.previous.take() {
            self.redactions = previous.masks;
            self.redaction_look = previous.look;
            self.redact.scanned = previous.scanned;
            self.redact.selected = None;
            self.redact.selected_group = None;
            self.redact.notice = None;
            self.redact.revision = self.redact.revision.wrapping_add(1);
        }
    }

    /// Replace the masks a finished scan covers. Only the scanned detectors'
    /// masks are replaced: manual masks and detectors the user did not run are
    /// left alone, and the whole change is one undo step.
    pub(crate) fn apply_scan_result(&mut self, targets: ScanTargets, masks: Vec<RedactionMask>) {
        self.record_redaction_edit();
        self.redactions.retain(|mask| match mask.kind {
            RedactionKind::Face => !targets.faces,
            RedactionKind::Text => !targets.text,
            RedactionKind::Manual => true,
        });
        self.redactions.extend(masks);
        self.redact.selected = None;
        self.redact.selected_group = None;
    }

    /// Trim every mask in a group to one edge, dropping the masks the edge
    /// leaves with no coverage. The caller records one undo step for the whole
    /// drag before the first boundary moves.
    pub(crate) fn trim_redaction_group(
        &mut self,
        masks: &[usize],
        edge: MaskEdge,
        source_t: f64,
        min_length: f64,
    ) -> bool {
        let mut changed = false;
        let mut remove = Vec::new();
        for &index in masks {
            let Some(mask) = self.redactions.get(index) else {
                continue;
            };
            // The new boundary lying at or past the mask's far edge leaves no
            // coverage, so the mask is removed instead of being clamped to the
            // one frame `trim_redaction_mask` keeps for a mask the drag does
            // not leave.
            let outside = match edge {
                MaskEdge::Start => mask
                    .spans
                    .last()
                    .is_some_and(|span| source_t >= span.end - 1e-9),
                MaskEdge::End => mask
                    .spans
                    .first()
                    .is_some_and(|span| source_t <= span.start + 1e-9),
            };
            let trimmed = if outside {
                None
            } else {
                trim_redaction_mask(mask, edge, source_t, min_length)
            };
            if outside {
                remove.push(index);
                continue;
            }
            if let Some(spans) = trimmed {
                self.redactions[index].spans = spans;
                changed = true;
            }
        }
        if !remove.is_empty() {
            remove.sort_unstable();
            remove.dedup();
            for index in remove.into_iter().rev() {
                if index < self.redactions.len() {
                    self.redactions.remove(index);
                }
            }
            changed = true;
        }
        if changed {
            self.redact.notice = None;
        }
        changed
    }

    /// Remove every mask in a group. The caller records one undo step.
    pub(crate) fn delete_redaction_group(&mut self, masks: &[usize]) -> bool {
        let mut indices: Vec<usize> = masks
            .iter()
            .copied()
            .filter(|&index| index < self.redactions.len())
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() {
            return false;
        }
        for index in indices.into_iter().rev() {
            self.redactions.remove(index);
        }
        self.redact.notice = None;
        true
    }

    pub(crate) fn active_redaction_segment(&self) -> Option<(f64, f64)> {
        self.placed_segment_slots()
            .into_iter()
            .find_map(|(i, at, start, end)| {
                (self.playhead_seconds >= at
                    && self.playhead_seconds < at + (end - start) / self.segment_speed(i))
                .then_some((start, end))
            })
    }

    pub(crate) fn has_active_redactions(&self) -> bool {
        if self.redactions.is_empty() {
            return false;
        }
        self.ordered_kept_segments()
            .into_iter()
            .any(|(start, end)| {
                self.redactions
                    .iter()
                    .any(|mask| mask.intersects(start, end))
            })
    }

    pub(crate) fn validate_redactions(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.redactions.iter().all(RedactionMask::is_valid),
            "{}",
            crate::i18n::t("Invalid redaction mask. Remove or replace it before exporting.")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> RedactionRect {
        RedactionRect {
            left: 0.25,
            top: 0.25,
            right: 0.75,
            bottom: 0.75,
        }
    }

    #[test]
    fn mask_spans_are_half_open() {
        let mask = RedactionMask {
            kind: RedactionKind::Manual,
            spans: vec![RedactionSpan {
                start: 1.0,
                end: 2.0,
                rect: rect(),
            }],
        };

        assert_eq!(mask.rect_at(0.999), None);
        assert_eq!(mask.rect_at(1.0), Some(rect()));
        assert_eq!(mask.rect_at(1.999), Some(rect()));
        assert_eq!(mask.rect_at(2.0), None);
        assert!(!mask.intersects(0.5, 1.0));
        assert!(mask.intersects(0.5, 1.001));
        assert!(mask.intersects(1.999, 3.0));
        assert!(!mask.intersects(2.0, 3.0));
    }

    fn state() -> super::super::model::VideoEditState {
        super::super::model::VideoEditState::new(super::super::model::VideoMetadata {
            path: std::path::PathBuf::from("/tmp/apexshot-redaction-unit.mp4"),
            duration_seconds: 10.0,
            width: 640,
            height: 480,
            file_size_bytes: 1,
            has_audio: false,
            frame_rate: 30.0,
        })
    }

    fn mask(kind: RedactionKind, start: f64, end: f64) -> RedactionMask {
        RedactionMask {
            kind,
            spans: vec![RedactionSpan {
                start,
                end,
                rect: rect(),
            }],
        }
    }

    #[test]
    fn apply_scan_result_replaces_only_the_scanned_kinds() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];

        state.apply_scan_result(
            ScanTargets {
                faces: true,
                text: false,
            },
            vec![mask(RedactionKind::Face, 4.0, 5.0)],
        );

        let kinds: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(
            kinds,
            [
                RedactionKind::Text,
                RedactionKind::Manual,
                RedactionKind::Face
            ]
        );
        assert_eq!(state.redactions[2].spans[0].start, 4.0);

        state.undo_redaction_edit();
        let restored: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(
            restored,
            [
                RedactionKind::Face,
                RedactionKind::Text,
                RedactionKind::Manual
            ]
        );
    }

    #[test]
    fn apply_scan_result_can_replace_both_automatic_kinds() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];

        state.apply_scan_result(
            ScanTargets {
                faces: true,
                text: true,
            },
            vec![mask(RedactionKind::Text, 5.0, 6.0)],
        );

        let kinds: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(kinds, [RedactionKind::Manual, RedactionKind::Text]);
        assert_eq!(state.redact.selected, None);
    }

    #[test]
    fn nothing_scanned_keeps_every_requested_kind() {
        let requested = ScanTargets {
            faces: true,
            text: true,
        };

        assert_eq!(
            remaining_scan_targets(requested, ScanTargets::default()),
            Some(requested)
        );
    }

    #[test]
    fn a_finished_scan_leaves_nothing_to_scan() {
        let scanned = ScanTargets {
            faces: true,
            text: true,
        };

        for requested in [
            ScanTargets {
                faces: true,
                text: false,
            },
            ScanTargets {
                faces: false,
                text: true,
            },
            ScanTargets {
                faces: true,
                text: true,
            },
        ] {
            assert_eq!(remaining_scan_targets(requested, scanned), None);
        }
    }

    #[test]
    fn a_partially_scanned_request_keeps_the_unscanned_kind() {
        let scanned = ScanTargets {
            faces: true,
            text: false,
        };

        assert_eq!(
            remaining_scan_targets(
                ScanTargets {
                    faces: true,
                    text: true,
                },
                scanned,
            ),
            Some(ScanTargets {
                faces: false,
                text: true,
            })
        );
    }

    #[test]
    fn undo_restores_the_scanned_record() {
        let mut state = state();
        state.redact.scanned.faces = true;
        state.record_redaction_edit();
        state.redact.scanned.text = true;

        state.undo_redaction_edit();

        assert_eq!(
            state.redact.scanned,
            ScanTargets {
                faces: true,
                text: false,
            }
        );
    }

    #[test]
    fn undo_restores_the_look_captured_with_the_edit() {
        let mut state = state();
        state.redaction_look = RedactionLook {
            style: RedactionStyle::Blur,
            strength: 0.8,
        };
        state.record_redaction_edit();
        state.redaction_look = RedactionLook {
            style: RedactionStyle::Solid,
            strength: 1.0,
        };

        state.undo_redaction_edit();

        assert_eq!(
            state.redaction_look,
            RedactionLook {
                style: RedactionStyle::Blur,
                strength: 0.8,
            }
        );
    }

    #[test]
    fn look_defaults_and_block_fraction_follow_the_contract() {
        let look = RedactionLook::default();
        assert_eq!(look.style, RedactionStyle::Pixelate);
        assert!((look.block_fraction() - 0.0075).abs() < 1e-9);

        let edge = RedactionLook {
            style: RedactionStyle::Blur,
            strength: 1.0,
        };
        assert!((edge.block_fraction() - 0.013).abs() < 1e-9);

        let damaged = RedactionLook {
            style: RedactionStyle::Pixelate,
            strength: f64::NAN,
        };
        assert!(damaged.block_fraction().is_finite());
        assert!(damaged.blur_amount().is_finite());
    }

    #[test]
    fn blur_amount_spreads_the_strength_slider_over_the_image_editor_range() {
        let amount = |strength| {
            RedactionLook {
                style: RedactionStyle::Blur,
                strength,
            }
            .blur_amount()
        };
        assert!((amount(0.0) - MIN_OBFUSCATE_AMOUNT).abs() < 1e-9);
        assert!((amount(0.5) - 13.0).abs() < 1e-9);
        assert!((amount(1.0) - MAX_OBFUSCATE_AMOUNT).abs() < 1e-9);
        assert!((amount(0.25) - 7.0).abs() < 1e-9);
        // Out-of-range and damaged strengths settle on the ends of the range,
        // like every other look value read from a project file.
        assert!((amount(-3.0) - MIN_OBFUSCATE_AMOUNT).abs() < 1e-9);
        assert!((amount(9.0) - MAX_OBFUSCATE_AMOUNT).abs() < 1e-9);
    }

    #[test]
    fn overlapping_or_empty_spans_are_invalid() {
        let empty = RedactionMask {
            kind: RedactionKind::Manual,
            spans: Vec::new(),
        };
        assert!(!empty.is_valid());

        let overlapping = RedactionMask {
            kind: RedactionKind::Manual,
            spans: vec![
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: rect(),
                },
                RedactionSpan {
                    start: 1.5,
                    end: 2.5,
                    rect: rect(),
                },
            ],
        };
        assert!(!overlapping.is_valid());

        let touching = RedactionMask {
            kind: RedactionKind::Manual,
            spans: vec![
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: rect(),
                },
                RedactionSpan {
                    start: 2.0,
                    end: 2.5,
                    rect: rect(),
                },
            ],
        };
        assert!(touching.is_valid());
    }

    const FRAME: f64 = 1.0 / 30.0;

    fn face(start: f64, end: f64) -> RedactionMask {
        mask(RedactionKind::Face, start, end)
    }

    fn spans(mask: &RedactionMask) -> Vec<(f64, f64)> {
        mask.spans
            .iter()
            .map(|span| (span.start, span.end))
            .collect()
    }

    #[test]
    fn a_manual_mask_follows_the_dragged_edge() {
        let mask = mask(RedactionKind::Manual, 2.0, 6.0);

        let start = trim_redaction_mask(&mask, MaskEdge::Start, 4.0, FRAME)
            .expect("a start drag inside the span trims it");
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: start
            }),
            [(4.0, 6.0)]
        );

        let end = trim_redaction_mask(&mask, MaskEdge::End, 3.0, FRAME)
            .expect("an end drag inside the span trims it");
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: end
            }),
            [(2.0, 3.0)]
        );

        // An edge dragged past the other one stops one frame short instead of
        // crossing it.
        let crossed_start = trim_redaction_mask(&mask, MaskEdge::Start, 9.0, FRAME)
            .expect("the start clamps to the opposite edge");
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: crossed_start
            }),
            [(6.0 - FRAME, 6.0)]
        );
        let crossed_end = trim_redaction_mask(&mask, MaskEdge::End, 0.0, FRAME)
            .expect("the end clamps to the opposite edge");
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: crossed_end
            }),
            [(2.0, 2.0 + FRAME)]
        );

        // Nothing moved: no undo step's worth of change.
        assert!(trim_redaction_mask(&mask, MaskEdge::Start, 2.0, FRAME).is_none());
        assert!(trim_redaction_mask(&mask, MaskEdge::End, 6.0, FRAME).is_none());
    }

    #[test]
    fn an_automatic_mask_drops_and_clips_spans_at_the_dragged_edge() {
        let mask = RedactionMask {
            kind: RedactionKind::Face,
            spans: vec![
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: rect(),
                },
                RedactionSpan {
                    start: 4.0,
                    end: 5.0,
                    rect: rect(),
                },
                RedactionSpan {
                    start: 7.0,
                    end: 8.0,
                    rect: rect(),
                },
            ],
        };

        let start = trim_redaction_mask(&mask, MaskEdge::Start, 1.5, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: start
            }),
            [(1.5, 2.0), (4.0, 5.0), (7.0, 8.0)]
        );

        let start = trim_redaction_mask(&mask, MaskEdge::Start, 4.5, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: start
            }),
            [(4.5, 5.0), (7.0, 8.0)]
        );

        let end = trim_redaction_mask(&mask, MaskEdge::End, 7.5, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: end
            }),
            [(1.0, 2.0), (4.0, 5.0), (7.0, 7.5)]
        );

        let end = trim_redaction_mask(&mask, MaskEdge::End, 4.2, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: mask.kind,
                spans: end
            }),
            [(1.0, 2.0), (4.0, 4.2)]
        );

        // An automatic mask cannot be stretched where nothing was detected.
        assert!(trim_redaction_mask(&mask, MaskEdge::Start, 0.2, FRAME).is_none());
        assert!(trim_redaction_mask(&mask, MaskEdge::End, 9.0, FRAME).is_none());
    }

    #[test]
    fn trimming_keeps_one_frame_of_the_mask() {
        let single = face(1.0, 2.0);

        let clipped = trim_redaction_mask(&single, MaskEdge::End, 1.0, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: single.kind,
                spans: clipped
            }),
            [(1.0, 1.0 + FRAME)]
        );

        let clipped = trim_redaction_mask(&single, MaskEdge::Start, 2.0, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: single.kind,
                spans: clipped
            }),
            [(2.0 - FRAME, 2.0)]
        );

        let manual = mask(RedactionKind::Manual, 2.0, 6.0);
        let clipped = trim_redaction_mask(&manual, MaskEdge::End, 2.0, FRAME).unwrap();
        assert_eq!(
            spans(&RedactionMask {
                kind: manual.kind,
                spans: clipped
            }),
            [(2.0, 2.0 + FRAME)]
        );
    }

    #[test]
    fn a_trimmed_automatic_mask_is_still_valid() {
        let mask = RedactionMask {
            kind: RedactionKind::Text,
            spans: vec![
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: rect(),
                },
                RedactionSpan {
                    start: 3.0,
                    end: 4.0,
                    rect: rect(),
                },
            ],
        };
        let start = trim_redaction_mask(&mask, MaskEdge::Start, 1.5, FRAME).unwrap();
        assert!(RedactionMask {
            kind: mask.kind,
            spans: start
        }
        .is_valid());
        let end = trim_redaction_mask(&mask, MaskEdge::End, 3.5, FRAME).unwrap();
        assert!(RedactionMask {
            kind: mask.kind,
            spans: end
        }
        .is_valid());
    }

    fn group_ranges(
        entries: &[(usize, RedactionKind, f64, f64)],
    ) -> Vec<(Option<usize>, RedactionKind, f64, f64)> {
        entries
            .iter()
            .map(|&(mask, kind, start, end)| (Some(mask), kind, start, end))
            .collect()
    }

    #[test]
    fn groups_merge_ranges_closer_than_the_gap() {
        let groups = group_redaction_ranges(&group_ranges(&[
            (0, RedactionKind::Face, 0.0, 1.0),
            (1, RedactionKind::Face, 1.29, 2.0),
            (2, RedactionKind::Text, 2.4, 3.0),
        ]));

        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].start, groups[0].end), (0.0, 2.0));
        assert_eq!(groups[0].masks, [0, 1]);
        assert_eq!(groups[1].masks, [2]);
    }

    #[test]
    fn groups_count_kinds_and_pick_majority_hues() {
        let groups = group_redaction_ranges(&group_ranges(&[
            (0, RedactionKind::Face, 0.0, 1.0),
            (1, RedactionKind::Text, 0.5, 1.2),
            (2, RedactionKind::Face, 0.8, 1.5),
        ]));

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].faces, 2);
        assert_eq!(groups[0].texts, 1);
        assert_eq!(groups[0].manuals, 0);
        assert_eq!(groups[0].masks, [0, 1, 2]);
        assert_eq!(groups[0].majority_kind(), Some(RedactionKind::Face));
        assert_eq!(groups[0].minority_kind(), Some(RedactionKind::Text));

        let manual = group_redaction_ranges(&group_ranges(&[(0, RedactionKind::Manual, 4.0, 5.0)]));
        assert_eq!(manual.len(), 1);
        assert_eq!(manual[0].majority_kind(), Some(RedactionKind::Manual));
        assert_eq!(manual[0].minority_kind(), None);
    }

    #[test]
    fn groups_are_empty_without_ranges() {
        assert!(group_redaction_ranges(&[]).is_empty());
    }

    /// A page scrolling under a steady detection stream keeps some face
    /// active the whole time, so only turnover dips reveal where one group
    /// should end and the next begin.
    #[test]
    fn long_ranges_split_at_turnover_dips() {
        let mut entries = Vec::new();
        let chunks = [
            (0usize, 4usize, 0.0, 3.0),
            (4, 8, 3.1, 6.0),
            (8, 10, 6.1, 9.0),
            (10, 14, 9.1, 12.0),
            (14, 15, 12.1, 15.0),
            (15, 19, 15.1, 17.5),
        ];
        for (first, last, start, end) in chunks {
            for index in first..last {
                entries.push((index, RedactionKind::Face, start, end));
            }
        }
        // One face tracked through the whole clip survives every split and is
        // counted in every group, as a mask spanning a split must be.
        entries.push((99, RedactionKind::Face, 0.0, 17.5));

        let groups = group_redaction_ranges(&group_ranges(&entries));
        assert_eq!(groups.len(), 6);
        for (group, expected) in groups.iter().zip([0.0, 3.0, 6.0, 9.0, 12.0, 15.0]) {
            assert!(
                (group.start - expected).abs() < 1e-6,
                "group starts at its turnover dip, got {} instead of {expected}",
                group.start
            );
            assert!(group.duration() > 0.0);
            assert!(
                group.duration() <= REDACTION_GROUP_MAX_SECONDS + 1e-9,
                "every split group stays inside the cap, got {}",
                group.duration()
            );
            assert!(
                group.masks.contains(&99),
                "a mask spanning a split belongs to each group it overlaps"
            );
        }
        assert!((groups.last().unwrap().end - 17.5).abs() < 1e-6);
    }

    #[test]
    fn ranges_within_the_cap_are_left_whole() {
        let groups = group_redaction_ranges(&group_ranges(&[
            (0, RedactionKind::Face, 1.0, 2.5),
            (1, RedactionKind::Text, 2.6, 4.9),
        ]));

        assert_eq!(groups.len(), 1);
        assert!((groups[0].start - 1.0).abs() < 1e-9);
        assert!((groups[0].end - 4.9).abs() < 1e-9);
        assert_eq!(groups[0].masks, [0, 1]);
    }

    #[test]
    fn trimming_a_group_removes_masks_with_no_coverage() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 1.0, 2.0),
            mask(RedactionKind::Face, 2.1, 3.0),
            mask(RedactionKind::Text, 10.0, 11.0),
        ];
        state.record_redaction_edit();

        assert!(state.trim_redaction_group(&[0, 1], MaskEdge::Start, 2.5, FRAME));

        // The first mask ends before the new start and is gone; the second
        // keeps only its covered tail. The mask outside the group is intact.
        assert_eq!(state.redactions.len(), 2);
        assert_eq!(spans(&state.redactions[0]), [(2.5, 3.0)]);
        assert_eq!(spans(&state.redactions[1]), [(10.0, 11.0)]);

        state.undo_redaction_edit();
        assert_eq!(state.redactions.len(), 3);
    }

    #[test]
    fn deleting_a_group_is_one_undo_step() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];
        state.record_redaction_edit();

        assert!(state.delete_redaction_group(&[0, 2]));
        assert_eq!(state.redactions.len(), 1);
        assert_eq!(state.redactions[0].kind, RedactionKind::Text);

        state.undo_redaction_edit();
        assert_eq!(state.redactions.len(), 3);
    }

    fn boxed(left: f64, top: f64, right: f64, bottom: f64) -> RedactionRect {
        RedactionRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn the_face_pass_waits_while_it_is_more_than_half_a_second_ahead() {
        assert!(face_pass_may_advance(0.5, 0.0));
        assert!(face_pass_may_advance(0.49, 0.0));
        assert!(!face_pass_may_advance(0.51, 0.0));
        assert!(face_pass_may_advance(12.4, 12.0));

        // Waiting is released when the text pass finishes or the scan cancels.
        assert!(face_pass_should_wait(0.9, 0.0, false, false));
        assert!(!face_pass_should_wait(0.9, 0.0, true, false));
        assert!(!face_pass_should_wait(0.9, 0.0, false, true));
        assert!(!face_pass_should_wait(0.9, 0.0, true, true));
    }

    #[test]
    fn combined_progress_is_the_slower_of_the_two_passes() {
        assert!((combined_scan_fraction(Some(0.4), Some(0.2)) - 0.2).abs() < 1e-9);
        assert!((combined_scan_fraction(Some(0.2), Some(0.4)) - 0.2).abs() < 1e-9);
        assert!((combined_scan_fraction(Some(0.4), None) - 0.4).abs() < 1e-9);
        assert!((combined_scan_fraction(None, Some(0.3)) - 0.3).abs() < 1e-9);
        assert_eq!(combined_scan_fraction(None, None), 0.0);
        assert_eq!(combined_scan_fraction(Some(1.5), Some(0.9)), 0.9);
    }

    #[test]
    fn a_moving_box_continues_while_a_distant_one_snaps_in() {
        let previous = vec![(RedactionKind::Face, boxed(0.10, 0.10, 0.30, 0.30))];
        let next = vec![
            (RedactionKind::Face, boxed(0.12, 0.10, 0.32, 0.30)),
            (RedactionKind::Text, boxed(0.60, 0.60, 0.80, 0.80)),
            (RedactionKind::Face, boxed(0.70, 0.70, 0.90, 0.90)),
        ];
        let matches = match_scan_boxes(&previous, &next);
        assert_eq!(matches[0], Some(0), "the moved face continues");
        assert_eq!(matches[1], None, "a different kind is a new box");
        assert_eq!(matches[2], None, "a distant face is a new box");

        // A box of the same kind that barely overlaps is new, and a previous
        // box is only claimed once.
        let still = vec![
            (RedactionKind::Face, boxed(0.10, 0.10, 0.30, 0.30)),
            (RedactionKind::Face, boxed(0.24, 0.10, 0.44, 0.30)),
        ];
        let duplicate = vec![
            (RedactionKind::Face, boxed(0.12, 0.10, 0.32, 0.30)),
            (RedactionKind::Face, boxed(0.12, 0.10, 0.32, 0.30)),
        ];
        let matches = match_scan_boxes(&still, &duplicate);
        assert!(matches[0].is_some());
        assert_eq!(matches[1], None, "a claimed box cannot be matched twice");
    }

    #[test]
    fn scan_frames_cap_the_width_and_keep_the_aspect() {
        assert_eq!(scan_frame_dimensions(1920, 1080), (640, 360));
        assert_eq!(scan_frame_dimensions(1280, 720), (640, 360));
        assert_eq!(scan_frame_dimensions(720, 1280), (640, 1137));
        assert_eq!(scan_frame_dimensions(640, 360), (640, 360));
        assert_eq!(scan_frame_dimensions(320, 240), (320, 240));
    }

    #[test]
    fn a_built_scan_frame_is_dimmed_and_downscaled() {
        let width = 1280_u32;
        let height = 720_u32;
        let rgb = vec![200u8; width as usize * height as usize * 3];
        let frame = build_scan_frame(
            &rgb,
            width,
            height,
            1.5,
            vec![(RedactionKind::Face, boxed(0.1, 0.1, 0.2, 0.2))],
            ScanCounts { faces: 3, texts: 1 },
        )
        .expect("a complete frame builds");
        assert_eq!((frame.width, frame.height), (640, 360));
        assert_eq!(frame.rgb.len(), 640 * 360 * 3);
        assert_eq!(frame.time, 1.5);
        assert_eq!(frame.boxes.len(), 1);
        assert_eq!(frame.counts, ScanCounts { faces: 3, texts: 1 });
        // Grey stays grey and dims: 200 * 0.85 = 170.
        assert!(frame.rgb.iter().all(|channel| *channel == 170));
        assert!(build_scan_frame(
            &rgb[..10],
            width,
            height,
            0.0,
            Vec::new(),
            ScanCounts::default()
        )
        .is_none());
    }

    #[test]
    fn the_scan_readout_formats_its_time_and_counts() {
        assert_eq!(scan_readout_time(12.44), "0:12.4");
        assert_eq!(scan_readout_time(0.0), "0:00.0");
        assert_eq!(
            scan_found_label(
                ScanTargets {
                    faces: true,
                    text: true,
                },
                (14, 2),
            ),
            "14 faces · 2 texts"
        );
        assert_eq!(
            scan_found_label(
                ScanTargets {
                    faces: true,
                    text: false,
                },
                (1, 0),
            ),
            "1 face"
        );
    }
}
