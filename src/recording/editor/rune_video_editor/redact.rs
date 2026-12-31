//! Redaction: scanning, hand-drawn masks, their preview and their inspector.
//! Masks live in the project in source coordinates, so the exporter and both
//! editors read the same ones.
use super::{background, theme::Theme, view::percent, widgets as w, Clip, Editor, VideoEditState};
use crate::capture::editor::rune_image_editor::icons::Icon;
use crate::recording::editor::redaction::{
    group_redaction_ranges, redaction_group_kind_phrase, redaction_group_timecode,
    remaining_scan_targets, scan_redactions, MaskEdge, RedactionGroup, RedactionKind,
    RedactionMask, RedactionNotice, RedactionRect, RedactionSpan, RedactionStyle, ScanReport,
    ScanTargets,
};
use rune::{col, el, row, Color, Cursor, El, ElementShader, Phase, ShaderSpec, Tx, Waker};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

/// A scan in flight. The model's session holds its cancel flag.
pub(super) struct Scan {
    targets: ScanTargets,
    cancel: Arc<AtomicBool>,
    /// Fraction done, faces found, texts found.
    progress: Arc<Mutex<(f64, usize, usize)>>,
    result: mpsc::Receiver<Result<ScanReport, String>>,
    shown: (u32, usize, usize),
}

/// A mask being drawn, moved or resized on the preview. Corners are fractions
/// of the source frame.
#[derive(Clone, Copy)]
pub(super) enum Draft {
    New {
        from: (f64, f64),
        to: (f64, f64),
    },
    Edit {
        index: usize,
        grip: Grip,
        origin: (f64, f64),
        from: RedactionRect,
        rect: RedactionRect,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Grip {
    Move,
    /// Which edges follow the pointer: right instead of left, bottom instead
    /// of top.
    Corner(bool, bool),
}

impl Grip {
    fn apply(self, rect: RedactionRect, dx: f64, dy: f64) -> Option<RedactionRect> {
        match self {
            Self::Move => {
                let dx = dx.clamp(-rect.left, 1.0 - rect.right);
                let dy = dy.clamp(-rect.top, 1.0 - rect.bottom);
                Some(RedactionRect {
                    left: rect.left + dx,
                    top: rect.top + dy,
                    right: rect.right + dx,
                    bottom: rect.bottom + dy,
                })
            }
            Self::Corner(right, bottom) => {
                let fixed = (
                    if right { rect.left } else { rect.right },
                    if bottom { rect.top } else { rect.bottom },
                );
                let moving = (
                    (if right { rect.right } else { rect.left } + dx).clamp(0.0, 1.0),
                    (if bottom { rect.bottom } else { rect.top } + dy).clamp(0.0, 1.0),
                );
                RedactionRect::from_corners(fixed, moving)
            }
        }
    }
}

/// The masks active at each stretch of the edit, in composition time.
pub(super) fn groups(m: &VideoEditState) -> Vec<RedactionGroup> {
    if m.redactions.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    for (segment, at, start, end) in m.placed_segment_slots() {
        let speed = m.segment_speed(segment);
        for (index, mask) in m.redactions.iter().enumerate() {
            for span in &mask.spans {
                let (a, b) = (span.start.max(start), span.end.min(end));
                if a < b {
                    ranges.push((
                        Some(index),
                        mask.kind,
                        at + (a - start) / speed,
                        at + (b - start) / speed,
                    ));
                }
            }
        }
    }
    group_redaction_ranges(&ranges)
}

pub(super) fn kind_color(kind: Option<RedactionKind>) -> u32 {
    match kind {
        Some(RedactionKind::Face) => 0x6d3fa8,
        Some(RedactionKind::Text) => 0x1c6b72,
        _ => 0x8a3a5c,
    }
}

fn kind_name(kind: RedactionKind) -> &'static str {
    match kind {
        RedactionKind::Face => "Face",
        RedactionKind::Text => "Private text",
        RedactionKind::Manual => "Drawn mask",
    }
}

impl Clip {
    pub(super) fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    /// Run the detectors that have not already finished on this recording.
    pub(super) fn request_scan(&mut self, targets: ScanTargets, wake: Waker) {
        if self.scanning() {
            return;
        }
        self.scan_targets = targets;
        self.pause();
        self.model.set_add_zoom_tool(false);
        self.model.redact.drawing = false;
        match remaining_scan_targets(targets, self.model.redact.scanned) {
            Some(remaining) => self.start_scan(remaining, wake),
            None => {
                let found = self.model.redactions.iter().any(|mask| match mask.kind {
                    RedactionKind::Face => targets.faces,
                    RedactionKind::Text => targets.text,
                    RedactionKind::Manual => false,
                });
                self.model.redact.notice = (!found).then_some(RedactionNotice::Empty);
            }
        }
    }

    pub(super) fn start_scan(&mut self, targets: ScanTargets, wake: Waker) {
        self.scan_targets = targets;
        let cancel = Arc::new(AtomicBool::new(false));
        let session = &mut self.model.redact;
        session.scan = Some(cancel.clone());
        session.scan_targets = Some(targets);
        session.notice = None;
        let path = self.model.footage_path();
        let duration = self.model.metadata.duration_seconds;
        let progress = Arc::new(Mutex::new((0.0, 0, 0)));
        let (flag, report, notify) = (cancel.clone(), progress.clone(), wake.clone());
        let result = background(wake, move || {
            scan_redactions(&path, duration, targets, &flag, |fraction, _, frame| {
                if let Ok(mut progress) = report.lock() {
                    progress.0 = fraction.clamp(0.0, 1.0);
                    if let Some(frame) = frame {
                        progress.1 = frame.counts.faces;
                        progress.2 = frame.counts.texts;
                    }
                }
                notify();
            })
            .map_err(|error| error.to_string())
        });
        self.scan = Some(Scan {
            targets,
            cancel,
            progress,
            result,
            shown: (0, 0, 0),
        });
    }

    pub(super) fn cancel_scan(&mut self) {
        if self.scan.take().is_some() {
            self.model.redact.cancel_scan();
            self.model.redact.scan_targets = None;
            self.model.redact.notice = Some(RedactionNotice::Cancelled);
        }
    }

    pub(super) fn poll_scan(&mut self) -> bool {
        let Some(scan) = &mut self.scan else {
            return false;
        };
        let result = match scan.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Scan did not finish".to_owned()),
            Err(mpsc::TryRecvError::Empty) => {
                let now = scan.progress.lock().map(|p| *p).unwrap_or_default();
                let now = ((now.0 * 100.0) as u32, now.1, now.2);
                let changed = now != scan.shown;
                scan.shown = now;
                return changed;
            }
        };
        let targets = scan.targets;
        let cancelled = scan.cancel.load(Ordering::Relaxed);
        self.scan = None;
        self.model.redact.scan = None;
        self.model.redact.scan_targets = None;
        match result {
            Ok(report) => {
                let empty = report.masks.is_empty();
                let text_failed = report.warning.is_some();
                self.model.apply_scan_result(targets, report.masks);
                // A failed text pass keeps the faces it found, so only the
                // face scan counts as finished.
                self.model.redact.scanned.faces |= targets.faces;
                self.model.redact.scanned.text |= targets.text && !text_failed;
                self.model.redact.notice = Some(match (empty, report.warning) {
                    (true, Some(warning)) => RedactionNotice::Failed(warning),
                    (false, Some(warning)) => RedactionNotice::ReadyWithWarning(warning),
                    (false, None) => RedactionNotice::Ready,
                    (true, None) => RedactionNotice::Empty,
                });
            }
            Err(error) => {
                self.model.redact.notice = Some(if cancelled {
                    RedactionNotice::Cancelled
                } else {
                    RedactionNotice::Failed(error)
                });
            }
        }
        true
    }

    /// Show a stretch of masks in the inspector and put the playhead on it.
    pub(super) fn pick_redaction(&mut self, start: f64, end: f64, mask: Option<usize>) {
        self.clear_picks();
        self.model.selected_segment = None;
        self.model.selected_zoom = None;
        self.model.redact.selected_group = Some((start, end));
        self.model.redact.selected = mask;
    }

    pub(super) fn clear_picks(&mut self) {
        self.audio = None;
        self.model.redact.selected = None;
        self.model.redact.selected_group = None;
    }

    fn picked_group(&self) -> Option<RedactionGroup> {
        let (start, _) = self.model.redact.selected_group?;
        groups(&self.model)
            .into_iter()
            .find(|g| start >= g.start - 1e-6 && start < g.end)
    }

    pub(super) fn delete_masks(&mut self, masks: &[usize]) {
        if self.scanning() || masks.is_empty() {
            return;
        }
        self.model.record_redaction_edit();
        self.model.delete_redaction_group(masks);
        self.model.redact.selected = None;
    }

    /// The selected mask, or every mask of the selected stretch.
    pub(super) fn delete_picked_redaction(&mut self) -> bool {
        let masks = match (self.model.redact.selected, self.picked_group()) {
            (Some(index), _) => vec![index],
            (None, Some(group)) => group.masks,
            _ => return false,
        };
        self.delete_masks(&masks);
        self.model.redact.selected_group = None;
        true
    }

    pub(super) fn trim_masks(&mut self, masks: &[usize], edge: MaskEdge, at: f64) {
        let Some((_, source)) = self
            .model
            .playback_position(at.clamp(0.0, self.model.content_end_seconds()))
        else {
            return;
        };
        if self.scanning() {
            return;
        }
        let frame = 1.0 / self.model.metadata.export_frame_rate().max(1.0);
        self.model.record_redaction_edit();
        self.model.trim_redaction_group(masks, edge, source, frame);
        self.model.redact.selected = None;
        self.model.redact.selected_group = None;
    }

    /// Move one end of a hand-drawn mask to the playhead.
    fn bound_manual(&mut self, start: bool) {
        let Some(index) = self.model.redact.selected else {
            return;
        };
        let at = self.source_time;
        let frame = 1.0 / self.model.metadata.export_frame_rate().max(1.0);
        let fits = self
            .model
            .redactions
            .get(index)
            .filter(|mask| mask.kind == RedactionKind::Manual)
            .and_then(|mask| mask.spans.first())
            .is_some_and(|span| {
                if start {
                    span.end - at >= frame
                } else {
                    at - span.start >= frame
                }
            });
        if !fits {
            return;
        }
        self.model.record_redaction_edit();
        if let Some(span) = self.model.redactions[index].spans.first_mut() {
            if start {
                span.start = at;
            } else {
                span.end = at;
            }
        }
    }

    /// Whether a mask covers any of the frame being shown.
    pub(super) fn masked_now(&self) -> bool {
        !self.masks_now().is_empty()
    }

    /// Where masks are on the frame being shown.
    fn masks_now(&self) -> Vec<(usize, RedactionRect)> {
        let time = self.player.presented_time().unwrap_or(self.source_time);
        let time = if self.playing.is_some() {
            time
        } else {
            self.source_time
        };
        self.model
            .redactions
            .iter()
            .enumerate()
            .filter_map(|(i, mask)| mask.rect_at(time).map(|rect| (i, rect)))
            .map(|(i, rect)| match self.draft {
                Some(Draft::Edit { index, rect, .. }) if index == i => (i, rect),
                _ => (i, rect),
            })
            .collect()
    }
}

/// Masks one shader pass can take; a frame with more gets black boxes.
const SHADED: usize = 15;

const SHADER: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let style = rune_param(0u);
    let block = vec2<f32>(rune_param(1u), rune_param(2u));
    let count = u32(rune_param(3u));
    for (var i = 0u; i < count; i = i + 1u) {
        let b = 4u + i * 4u;
        let lo = vec2<f32>(rune_param(b), rune_param(b + 1u));
        let hi = vec2<f32>(rune_param(b + 2u), rune_param(b + 3u));
        if (in.uv.x < lo.x || in.uv.y < lo.y || in.uv.x > hi.x || in.uv.y > hi.y) {
            continue;
        }
        if (style > 1.5) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        var sum = vec4<f32>(0.0);
        if (style < 0.5) {
            // Mosaic: every pixel of a cell shows the cell's average.
            let cell = lo + floor((in.uv - lo) / block) * block;
            for (var y = 0; y < 4; y = y + 1) {
                for (var x = 0; x < 4; x = x + 1) {
                    let at = cell + block * (vec2<f32>(f32(x), f32(y)) + 0.5) / 4.0;
                    sum = sum + rune_sample(min(at, hi));
                }
            }
            return sum / 16.0;
        }
        var total = 0.0;
        for (var y = -6; y <= 6; y = y + 1) {
            for (var x = -6; x <= 6; x = x + 1) {
                let step = vec2<f32>(f32(x), f32(y)) / 6.0;
                let weight = exp(-2.5 * dot(step, step));
                sum = sum + rune_sample(clamp(in.uv + step * block, lo, hi)) * weight;
                total = total + weight;
            }
        }
        return sum / total;
    }
    return rune_sample(in.uv);
}
"#;

/// Grow a mask outward to whole mosaic blocks, centred on it, so its edges
/// never end in a strip of narrow cells that leaves the content readable.
fn grown(r: RedactionRect, block: (f64, f64)) -> RedactionRect {
    let side = |start: f64, end: f64, block: f64| {
        let size = end - start;
        let grow = ((size / block).ceil() * block - size) / 2.0;
        ((start - grow).max(0.0), (end + grow).min(1.0))
    };
    let (left, right) = side(r.left, r.right, block.0);
    let (top, bottom) = side(r.top, r.bottom, block.1);
    RedactionRect {
        left,
        top,
        right,
        bottom,
    }
}

/// Conceal the masked parts of the footage element, whose own coordinates are
/// the source frame's.
pub(super) fn conceal(c: &Clip, footage: El) -> El {
    let masks = c.masks_now();
    if masks.is_empty() {
        return footage;
    }
    let look = c.model.redaction_look;
    let width = f64::from(c.model.metadata.width.max(1));
    let height = f64::from(c.model.metadata.height.max(1));
    let cell = (look.block_fraction() * width).round().max(1.0);
    let grid = (cell / width, cell / height);
    let (style, block) = match look.style {
        RedactionStyle::Pixelate => (0.0, grid),
        RedactionStyle::Blur => {
            let radius = look.blur_amount() * 2.0;
            (1.0, (radius / width, radius / height))
        }
        RedactionStyle::Solid => (2.0, grid),
    };
    let count = masks.len().min(SHADED);
    let mut shader = ElementShader::new(&ShaderSpec::new(SHADER)).uniform_vec4([
        style,
        block.0 as f32,
        block.1 as f32,
        count as f32,
    ]);
    for &(_, r) in &masks[..count] {
        // Solid covers exactly the mask; the others grow to whole cells.
        let r = if look.style == RedactionStyle::Solid {
            r
        } else {
            grown(r, grid)
        };
        shader =
            shader.uniform_vec4([r.left as f32, r.top as f32, r.right as f32, r.bottom as f32]);
    }
    footage.shader(shader)
}

/// Mask outlines, the selected mask's grips and the rectangle being drawn,
/// placed over the camera's view `(x, y, width, height)` of the source.
pub(super) fn outlines(c: &Clip, view: (f64, f64, f64, f64), width: f32, height: f32) -> Vec<El> {
    let (x, y, cw, ch) = view;
    let sw = f64::from(c.model.metadata.width.max(1));
    let sh = f64::from(c.model.metadata.height.max(1));
    let (sx, sy) = (
        f64::from(width) / cw.max(1.0),
        f64::from(height) / ch.max(1.0),
    );
    let place = |r: RedactionRect| {
        (
            ((r.left * sw - x) * sx) as f32,
            ((r.top * sh - y) * sy) as f32,
            (((r.right - r.left) * sw * sx) as f32).max(1.0),
            (((r.bottom - r.top) * sh * sy) as f32).max(1.0),
        )
    };
    let boxed = |r, stroke: f32, color: Color| {
        let (left, top, w, h) = place(r);
        el().absolute(left, top)
            .size(w, h)
            .border(stroke, color)
            .inert()
    };
    let editing = c.tool == super::view::Tool::Redact;
    let mut layers = Vec::new();
    for (i, (index, rect)) in c.masks_now().into_iter().enumerate() {
        if i >= SHADED {
            let (left, top, w, h) = place(rect);
            layers.push(
                el().absolute(left, top)
                    .size(w, h)
                    .fill(Color::srgb(0))
                    .inert(),
            );
        }
        let selected = c.model.redact.selected == Some(index);
        if !editing && !selected {
            continue;
        }
        layers.push(boxed(
            rect,
            if selected { 1.5 } else { 1.0 },
            Color::WHITE.alpha(if selected { 1.0 } else { 0.55 }),
        ));
        let manual = c
            .model
            .redactions
            .get(index)
            .is_some_and(|mask| mask.kind == RedactionKind::Manual);
        if selected && manual {
            let (left, top, w, h) = place(rect);
            for (px, py) in [
                (left, top),
                (left + w, top),
                (left, top + h),
                (left + w, top + h),
            ] {
                layers.push(
                    el().absolute(px - 4.0, py - 4.0)
                        .size(8.0, 8.0)
                        .radius(2.0)
                        .fill(Color::WHITE)
                        .inert(),
                );
            }
        }
    }
    if let Some(Draft::New { from, to }) = c.draft {
        if let Some(rect) = RedactionRect::from_corners(from, to) {
            layers.push(boxed(rect, 1.5, Color::WHITE));
        }
    }
    layers
}

/// Drawing, picking, moving and resizing masks on the preview.
pub(super) fn gestures(viewport: El, view: (f64, f64, f64, f64)) -> El {
    viewport
        .key("footage")
        .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
            let Some(c) = &mut s.clip else { return };
            if d.w <= 0.0 || d.h <= 0.0 || c.scanning() {
                return;
            }
            let (x, y, cw, ch) = view;
            let sw = f64::from(c.model.metadata.width.max(1));
            let sh = f64::from(c.model.metadata.height.max(1));
            let at = (
                ((x + f64::from(d.x / d.w) * cw) / sw).clamp(0.0, 1.0),
                ((y + f64::from(d.y / d.h) * ch) / sh).clamp(0.0, 1.0),
            );
            // Nine points of slop around a corner, in source fractions.
            let reach = (
                9.0 * cw / f64::from(d.w) / sw,
                9.0 * ch / f64::from(d.h) / sh,
            );
            match d.phase {
                Phase::Down => c.press_mask(at, reach),
                _ => {
                    match &mut c.draft {
                        Some(Draft::New { to, .. }) => *to = at,
                        Some(Draft::Edit {
                            grip,
                            origin,
                            from,
                            rect,
                            ..
                        }) => {
                            if let Some(next) = grip.apply(*from, at.0 - origin.0, at.1 - origin.1)
                            {
                                *rect = next;
                            }
                        }
                        None => {}
                    }
                    if d.phase == Phase::Up {
                        c.release_mask(reach);
                    }
                }
            }
        })
}

impl Clip {
    fn press_mask(&mut self, at: (f64, f64), reach: (f64, f64)) {
        self.pause();
        if self.model.redact.drawing {
            self.draft = Some(Draft::New { from: at, to: at });
            return;
        }
        let near = |a: f64, b: f64, slop: f64| (a - b).abs() <= slop;
        let inside = |r: RedactionRect| {
            at.0 >= r.left && at.0 <= r.right && at.1 >= r.top && at.1 <= r.bottom
        };
        let masks = self.masks_now();
        let selected = self.model.redact.selected;
        if let Some(&(index, rect)) = masks.iter().find(|(i, _)| Some(*i) == selected) {
            let manual = self.model.redactions[index].kind == RedactionKind::Manual;
            let corner = [(false, false), (true, false), (false, true), (true, true)]
                .into_iter()
                .find(|&(right, bottom)| {
                    near(at.0, if right { rect.right } else { rect.left }, reach.0)
                        && near(at.1, if bottom { rect.bottom } else { rect.top }, reach.1)
                });
            if manual && (corner.is_some() || inside(rect)) {
                self.draft = Some(Draft::Edit {
                    index,
                    grip: corner.map_or(Grip::Move, |(r, b)| Grip::Corner(r, b)),
                    origin: at,
                    from: rect,
                    rect,
                });
                return;
            }
        }
        match masks.iter().rev().find(|(_, rect)| inside(*rect)) {
            Some(&(index, _)) => {
                let now = self.model.playhead_seconds;
                let end = groups(&self.model)
                    .into_iter()
                    .find(|g| now >= g.start - 1e-6 && now < g.end)
                    .map_or((now, now + 0.1), |g| (g.start, g.end));
                self.pick_redaction(end.0.max(now.min(end.1)), end.1, Some(index));
            }
            None => {
                self.model.redact.selected = None;
                self.model.redact.selected_group = None;
            }
        }
    }

    fn release_mask(&mut self, reach: (f64, f64)) {
        match self.draft.take() {
            Some(Draft::New { from, to }) => {
                self.model.redact.drawing = false;
                // A click is not a mask.
                if (to.0 - from.0).abs() < reach.0 * 0.5 || (to.1 - from.1).abs() < reach.1 * 0.5 {
                    return;
                }
                let (Some(rect), Some((start, end))) = (
                    RedactionRect::from_corners(from, to),
                    self.model.active_redaction_segment(),
                ) else {
                    return;
                };
                self.model.record_redaction_edit();
                self.model.redactions.push(RedactionMask {
                    kind: RedactionKind::Manual,
                    spans: vec![RedactionSpan { start, end, rect }],
                });
                self.model.redact.notice = None;
                let index = self.model.redactions.len() - 1;
                let now = self.model.playhead_seconds;
                self.pick_redaction(now, now + 0.1, Some(index));
            }
            Some(Draft::Edit { index, rect, .. }) => {
                self.model.resize_manual_redaction(index, rect);
            }
            None => {}
        }
    }
}

fn tile(key: &'static str, title: &'static str, detail: &'static str, on: bool, t: &Theme) -> El {
    col()
        .key(key)
        .role("button")
        .label(title)
        .checked(on)
        .focusable(true)
        .grow(1.)
        .w(0.)
        .h(58.)
        .px(10.)
        .gap(3.)
        .justify_center()
        .radius(8.)
        .fill(if on { t.selected } else { t.hover })
        .border(
            1.,
            if on {
                t.text.alpha(0.55)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(if on { t.selected_hover } else { t.press })
        .cursor(Cursor::Pointer)
        .child(w::label(title, 12., 600., t.text))
        .child(w::label(detail, 11., 400., t.text_muted))
}

fn scan_tile(
    key: &'static str,
    title: &'static str,
    detail: &'static str,
    targets: ScanTargets,
    t: &Theme,
) -> El {
    tile(key, title, detail, false, t).on_press(move |s: &mut Editor, tx: &mut Tx| {
        tx.request_poll();
        let wake = s.wake.clone();
        if let (Some(c), Some(wake)) = (&mut s.clip, wake) {
            c.request_scan(targets, wake);
        }
    })
}

/// The Redact tab.
pub(super) fn panel(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let targets = |faces, text| ScanTargets { faces, text };
    let mut find = w::section("redact", t)
        .gap(6.)
        .child(w::section_header("Redact", t));
    if let Some(scan) = &c.scan {
        let (done, faces, texts) = scan.shown;
        let what = match (scan.targets.faces, scan.targets.text) {
            (true, true) => "faces and private text",
            (true, false) => "faces",
            _ => "private text",
        };
        find = find
            .child(
                w::label(
                    &format!("Scanning for {what}  ·  {done}%"),
                    12.,
                    500.,
                    t.text,
                )
                .w_full()
                .wrap(),
            )
            .child(
                el().w_full().h(6.).radius(3.).fill(t.hover).child(
                    el().absolute(0., 0.)
                        .w_frac(done.min(100) as f32 / 100.)
                        .h_full()
                        .radius(3.)
                        .fill(t.text.alpha(0.8)),
                ),
            )
            .child(w::label(
                &format!("Found {faces} faces and {texts} texts"),
                12.,
                400.,
                t.text_muted,
            ))
            .child(
                w::text_button("scan-cancel", "Cancel scan", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.cancel_scan();
                        }
                    },
                ),
            );
    } else {
        find = find
            .child(
                row()
                    .w_full()
                    .gap(6.)
                    .child(scan_tile(
                        "scan-all",
                        "Everything",
                        "Faces and text",
                        targets(true, true),
                        t,
                    ))
                    .child(scan_tile(
                        "scan-faces",
                        "Faces",
                        "Track and hide",
                        targets(true, false),
                        t,
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.)
                    .child(scan_tile(
                        "scan-text",
                        "Private text",
                        "Emails, numbers",
                        targets(false, true),
                        t,
                    ))
                    .child(
                        tile(
                            "draw-mask",
                            "Draw mask",
                            "Drag on video",
                            m.redact.drawing,
                            t,
                        )
                        .on_press(|s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.pause();
                                c.model.set_add_zoom_tool(false);
                                c.model.redact.drawing = !c.model.redact.drawing;
                            }
                        }),
                    ),
            );
    }
    let (notice, detail) = match &m.redact.notice {
        _ if m.redact.drawing => (
            "Drag over the area you want to cover. Esc cancels.".to_owned(),
            None,
        ),
        Some(RedactionNotice::Cancelled) => ("Scan cancelled.".into(), None),
        Some(RedactionNotice::Empty) => ("Nothing private found.".into(), None),
        Some(RedactionNotice::Ready) => ("Review the masks before exporting.".into(), None),
        Some(RedactionNotice::ReadyWithWarning(warning)) => (
            "The private text scan failed, so only faces were masked.".into(),
            Some(warning.clone()),
        ),
        Some(RedactionNotice::Failed(error)) => {
            ("Scan failed. Try again.".into(), Some(error.clone()))
        }
        None => (String::new(), None),
    };
    if !notice.is_empty() {
        let mut line = w::label(&notice, 12., 400., t.text_secondary)
            .w_full()
            .wrap();
        if let Some(detail) = detail {
            line = line.help(detail);
        }
        find = find.child(line);
    }
    let scanned = m.redact.scanned;
    if !c.scanning() && !m.redactions.is_empty() && (scanned.faces || scanned.text) {
        find = find.child(
            w::text_button("scan-again", "Scan again", t, false).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    let wake = s.wake.clone();
                    if let (Some(c), Some(wake)) = (&mut s.clip, wake) {
                        c.pause();
                        c.start_scan(c.model.redact.scanned, wake);
                    }
                },
            ),
        );
    }
    let mut panel = col().w_full().gap(12.).child(find);

    let mut look = w::section("redact-style", t)
        .gap(6.)
        .child(w::section_header("Style", t));
    let mut styles = w::segment_tray("redact-look", t);
    for (name, style) in [
        ("Pixelate", RedactionStyle::Pixelate),
        ("Blur", RedactionStyle::Blur),
        ("Solid", RedactionStyle::Solid),
    ] {
        styles = styles.child(
            w::segment_button(
                format!("look-{name}"),
                name,
                m.redaction_look.style == style,
                t,
            )
            .grow(1.)
            .center()
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.model.redaction_look.style = style;
                }
            }),
        );
    }
    look = look.child(styles);
    if m.redaction_look.style != RedactionStyle::Solid {
        look = look.child(percent(
            "redact-strength",
            "Strength",
            m.redaction_look.strength,
            t,
            |c, v| c.model.redaction_look.strength = v,
        ));
    }
    panel = panel.child(w::group_divider(t)).child(look);

    let found = groups(m);
    if !found.is_empty() || m.redact.can_undo() {
        let mut list = w::section("redact-list", t)
            .gap(4.)
            .child(w::section_header("Masks", t));
        for (i, group) in found.into_iter().enumerate() {
            let on = m
                .redact
                .selected_group
                .is_some_and(|(at, _)| at >= group.start - 1e-6 && at < group.end);
            let text = format!(
                "{}   {}",
                redaction_group_timecode(group.start),
                redaction_group_kind_phrase(&group)
            );
            list = list.child(
                row()
                    .key(format!("mask-group-{i}"))
                    .role("button")
                    .label(text.clone())
                    .checked(on)
                    .focusable(true)
                    .w_full()
                    .h(30.)
                    .px(8.)
                    .gap(8.)
                    .items_center()
                    .radius(6.)
                    .fill(if on { t.selected } else { t.hover })
                    .hover(t.press)
                    .cursor(Cursor::Pointer)
                    .child(
                        el().size(8., 8.)
                            .radius(2.)
                            .fill(Color::srgb(kind_color(group.majority_kind()))),
                    )
                    .child(w::label(&text, 12., 500., t.text).truncate())
                    .on_press(move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.pick_redaction(group.start, group.end, None);
                            c.seek_edit(group.start);
                        }
                    }),
            );
        }
        if m.redact.can_undo() && !c.scanning() {
            list = list.child(
                w::text_button("redact-undo", "Undo mask change", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.undo_redaction_edit();
                        }
                    },
                ),
            );
        }
        panel = panel.child(w::group_divider(t)).child(list);
    }
    panel
}

/// The selected stretch of masks, on the right.
pub(super) fn inspector(c: &Clip, t: &Theme) -> Option<El> {
    let m = &c.model;
    let group = c.picked_group();
    let masks = match (&group, m.redact.selected) {
        (Some(group), _) => group.masks.clone(),
        (None, Some(index)) if index < m.redactions.len() => vec![index],
        _ => return None,
    };
    let mut panel = w::section("redaction-inspector", t)
        .gap(6.)
        .child(w::section_header("Redaction", t));
    for &index in masks.iter().take(40) {
        let Some(mask) = m.redactions.get(index) else {
            continue;
        };
        let on = m.redact.selected == Some(index);
        let span = mask
            .spans
            .first()
            .zip(mask.spans.last())
            .map_or(0.0, |(a, b)| b.end - a.start);
        panel = panel.child(
            row()
                .w_full()
                .gap(4.)
                .items_center()
                .child(
                    w::text_button(
                        format!("mask-{index}"),
                        format!("{}  ·  {span:.1}s", kind_name(mask.kind)),
                        t,
                        false,
                    )
                    .checked(on)
                    .fill(if on { t.selected } else { t.hover })
                    .grow(1.)
                    .min_w(0.)
                    .on_press(move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.redact.selected = Some(index);
                        }
                    }),
                )
                .child(
                    w::plain_icon_button("delete-mask", Icon::Trash, "Remove mask", t)
                        .key(format!("delete-mask-{index}"))
                        .size(28., 28.)
                        .on_press(move |s: &mut Editor, _: &mut Tx| {
                            s.confirm_delete(super::dialogs::Delete::Masks(vec![index]));
                        }),
                ),
        );
    }
    let manual = m
        .redact
        .selected
        .and_then(|i| m.redactions.get(i))
        .is_some_and(|mask| mask.kind == RedactionKind::Manual);
    if manual {
        let bound = |key, title, start: bool| {
            w::text_button(key, title, t, false).grow(1.).on_press(
                move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.bound_manual(start);
                    }
                },
            )
        };
        panel = panel
            .child(w::label(
                "Move this mask's ends to the playhead",
                12.,
                400.,
                t.text_muted,
            ))
            .child(
                row()
                    .w_full()
                    .gap(6.)
                    .child(bound("mask-start", "Start here", true))
                    .child(bound("mask-end", "End here", false)),
            );
    }
    if masks.len() > 1 {
        panel = panel.child(
            w::text_button("delete-group", "Remove all here", t, false).on_press(
                move |s: &mut Editor, _: &mut Tx| {
                    s.confirm_delete(super::dialogs::Delete::Masks(masks.clone()));
                },
            ),
        );
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::VideoMetadata;

    fn rect() -> RedactionRect {
        RedactionRect {
            left: 0.2,
            top: 0.2,
            right: 0.4,
            bottom: 0.4,
        }
    }

    #[test]
    fn moving_and_resizing_stay_inside_the_frame() {
        let moved = Grip::Move.apply(rect(), 2.0, -2.0).unwrap();
        assert_eq!((moved.right, moved.top), (1.0, 0.0));
        let grown = Grip::Corner(true, true).apply(rect(), 0.1, 0.2).unwrap();
        assert!((grown.right - 0.5).abs() < 1e-9 && (grown.bottom - 0.6).abs() < 1e-9);
        assert_eq!(grown.left, 0.2);
    }

    #[test]
    fn groups_follow_cuts_and_speed_in_composition_time() {
        let mut m = VideoEditState::new(VideoMetadata {
            path: "rune-redact-test.mp4".into(),
            width: 1280,
            height: 720,
            duration_seconds: 10.0,
            frame_rate: 30.0,
            file_size_bytes: 0,
            has_audio: false,
        });
        m.redactions.push(RedactionMask {
            kind: RedactionKind::Manual,
            spans: vec![RedactionSpan {
                start: 6.0,
                end: 8.0,
                rect: rect(),
            }],
        });
        m.add_cut(4.0);
        m.selected_segment = Some(1);
        m.set_selected_clip_speed(2.0);
        super::super::sequence::pack(&mut m);
        let found = groups(&m);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start, found[0].end), (5.0, 6.0));
    }
}
