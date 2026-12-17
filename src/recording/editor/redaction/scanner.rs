use super::gpu::GpuSession;
use super::motion::{self, ScrollMotion};
use super::priority;
use super::text_scan;
use super::{
    build_scan_frame, combined_scan_fraction, face_pass_publishes, RedactionKind, RedactionMask,
    RedactionRect, RedactionSpan, ScanCounts, ScanFrame, ScanHit, ScanReport, ScanTargets,
    SCAN_FRAME_MAX_FPS, SCAN_TEXT_ATTACH_SECONDS,
};
use anyhow::{anyhow, Context};
use rten_tensor::{prelude::*, NdTensor};
use std::io::Read;
use std::path::Path;
use std::process::{ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The face model's expected long side and the decode cap for the face pass.
/// The model is fully convolutional, so it sees the decoded frame at 1:1.
const MODEL_LONG_SIDE: u32 = 1280;
/// The model's output grid assumes both input dimensions are multiples of
/// this; smaller frames are padded on the bottom and right.
const MODEL_MULTIPLE: u32 = 32;
/// Face sampling interval while the page is still: 10 fps.
const STEP: f64 = 0.1;
/// Extra source frames either side of a moving range that still sample
/// densely. The edge of a scroll is where a face enters or leaves motion, so
/// a small margin catches it without paying native-rate inference across the
/// whole still gap.
const MOVING_RANGE_PAD_FRAMES: f64 = 1.0;
/// How long a face mask stays on past its first and last detection, at its
/// own position along the scroll. Four frames at 60 fps, two at 30.
const EDGE_MARGIN_SECONDS: f64 = 4.0 / 60.0;
/// Stored span rects are padded once, so a cap stated in padded area converts
/// to unpadded area by dividing by this factor.
const PADDED_AREA_FACTOR: f64 = (1.0 + 2.0 * PADDING) * (1.0 + 2.0 * PADDING);
const SCORE_MIN: f32 = 0.60;
/// Lowest score a detection needs to keep an already confirmed face covered.
/// A face at an awkward angle or in low light (measured: a dark profile at a
/// microphone) can hover between 0.4 and 0.6 for seconds, so at the
/// confirmation score alone its mask flickers on and off. A detection between
/// the two scores joins a track like any other, but only a track holding at
/// least one detection at `SCORE_MIN` becomes a mask.
const SCORE_KEEP: f32 = 0.35;
/// Suppress a lower-score box overlapping a kept box from another stride.
const NMS_IOU: f64 = 0.30;
/// Suppress a lower-score box when this much of it sits inside a kept box.
const CONTAINMENT_SUPPRESS: f64 = 0.70;
const TRACK_IOU: f64 = 0.15;
/// When the measured scroll predicts the face, the detection's centre must
/// land within this many face sizes of it. A repeated page offers the same
/// face elsewhere; that copy is a new track, not a continuation.
const MATCH_CENTER_SIDES: f64 = 0.5;
const PADDING: f64 = 0.12;
/// Largest per-frame move a fallback lead or tail allows, as a fraction of the
/// face's larger side; a faster link is treated as implausible and held still.
const FALLBACK_MAX_FRAME_SIDES: f64 = 0.5;
/// How far the face's own page-space motion may dilate a frame between sparse
/// samples, as a fraction of its larger side.
const FACE_MOVE_DILATION_SIDES: f64 = 0.15;
/// A detection whose edge lands this close to a page edge is treated as cut
/// off by it: the detector returns a smaller or shifted box there, so those
/// detections do not set the steady size and may grow through the edge.
const STEADY_EDGE_TOLERANCE: f64 = 0.01;
/// Each detection's box is grown to the steady target, but never past this
/// multiple of its own size unless a page edge hides part of the face.
const STEADY_GROWTH_LIMIT: f64 = 1.5;
/// Half-width of the sliding window used for a face that is really resizing.
const STEADY_WINDOW_SECONDS: f64 = 0.5;
/// Neighbours either side included in the page-space centre median.
const STEADY_SMOOTH_NEIGHBOURS: usize = 2;
/// Percentile of a track's detections used as the steady target.
const STEADY_TARGET_PERCENT: f64 = 0.95;
/// Percentile whose ratio to the target marks a really resizing face.
const STEADY_BASE_PERCENT: f64 = 0.10;
/// Size ratio above which a track is treated as a face that is really
/// resizing rather than detector wobble.
const STEADY_ZOOM_RATIO: f64 = 1.5;
const MAX_FACES_PER_FRAME: usize = 64;
const MAX_SPANS: usize = 100_000;
/// Longest a track can go without a detection and still be matched.
const MAX_MISS_SECONDS: f64 = 0.5;
/// Center-distance match limit, in multiples of the detection's larger side.
const MATCH_DISTANCE_SIDES: f64 = 1.2;
const MIN_SIZE_RATIO: f64 = 0.6;
const MAX_SIZE_RATIO: f64 = 1.6;
/// How much decoded video is read ahead between inference batches. Reading a
/// batch while the CPU is idle lets ffmpeg run at full speed and then stay
/// blocked on the pipe while the model runs, so decoder and inference do not
/// compete for the same cores. It also bounds memory to one batch.
const READAHEAD_BYTES: usize = 32 * 1024 * 1024;
/// Upper bound on a batch, so a tiny frame size does not buffer a whole clip.
const MAX_READAHEAD_FRAMES: usize = 32;
/// Smallest source-time gap between two frames published to the preview.
const SCAN_FRAME_MIN_INTERVAL: f64 = 1.0 / SCAN_FRAME_MAX_FPS;
const MODEL: &[u8] = include_bytes!("../../../../assets/face-redaction/model.onnx");
/// The face model's outputs in the order [`FaceDetector::detect`] reads them.
const FACE_OUTPUT_NAMES: [&str; 9] = [
    "cls_8", "cls_16", "cls_32", "obj_8", "obj_16", "obj_32", "bbox_8", "bbox_16", "bbox_32",
];

/// The meeting point of the face and text passes of a combined scan.
///
/// Neither pass waits for the other: each runs at its own speed on its half of
/// the cores and takes the whole CPU once the other is done. Both leave the
/// boxes they find here with their scanned-up-to time, so whichever pass is
/// further behind publishes the live frame with the other pass's boxes for
/// that moment, and the preview frame, the boxes and the timeline head stay on
/// one moment.
pub(super) struct ScanGate {
    state: Mutex<GateState>,
}

struct GateState {
    text_time: f64,
    text_done: bool,
    text_hits: Vec<ScanHit>,
    text_count: usize,
    face_time: f64,
    face_done: bool,
    face_hits: Vec<ScanHit>,
    face_count: usize,
}

impl ScanGate {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                text_time: 0.0,
                text_done: false,
                text_hits: Vec::new(),
                text_count: 0,
                face_time: 0.0,
                face_done: false,
                face_hits: Vec::new(),
                face_count: 0,
            }),
        }
    }

    /// Record the text pass's scanned-up-to time, the boxes it found on that
    /// sample, and the distinct text tracks it has matched so far.
    pub(super) fn text_sampled(&self, time: f64, boxes: &[ScanHit], count: usize) {
        let mut state = self.state.lock().unwrap();
        state.text_time = state.text_time.max(time);
        state.text_hits.extend_from_slice(boxes);
        state.text_count = count;
    }

    /// Record the face pass's scanned-up-to time, the boxes it found on that
    /// frame, and the distinct faces it has confirmed so far.
    fn face_sampled(&self, time: f64, boxes: &[ScanHit], count: usize) {
        let mut state = self.state.lock().unwrap();
        state.face_time = state.face_time.max(time);
        state.face_hits.extend_from_slice(boxes);
        state.face_count = count;
    }

    /// Distinct text tracks the text pass has matched so far.
    pub(super) fn text_count(&self) -> usize {
        self.state.lock().unwrap().text_count
    }

    /// Distinct faces the face pass has confirmed so far.
    pub(super) fn face_count(&self) -> usize {
        self.state.lock().unwrap().face_count
    }

    /// Whether the text pass has finished, so the face pass may use the whole
    /// CPU instead of only its half.
    pub(super) fn text_finished(&self) -> bool {
        self.state.lock().unwrap().text_done
    }

    /// Whether the face pass has finished, so the text pass may use the whole
    /// CPU instead of only its half.
    pub(super) fn face_finished(&self) -> bool {
        self.state.lock().unwrap().face_done
    }

    /// The text pass is done; the face pass publishes every frame from here.
    pub(super) fn finish_text(&self) {
        self.state.lock().unwrap().text_done = true;
    }

    /// The face pass is done; the text pass publishes every frame from here.
    fn finish_face(&self) {
        self.state.lock().unwrap().face_done = true;
    }

    /// Whether the face pass, at `time`, is the one further behind and so
    /// publishes the live frame.
    fn face_publishes(&self, time: f64) -> bool {
        let state = self.state.lock().unwrap();
        face_pass_publishes(time, state.text_time, state.text_done)
    }

    /// Whether the text pass, at `time`, is the one further behind and so
    /// publishes the live frame.
    pub(super) fn text_publishes(&self, time: f64) -> bool {
        let state = self.state.lock().unwrap();
        state.face_done || !face_pass_publishes(state.face_time, time, false)
    }

    /// The text boxes to draw on a published face frame at `time`.
    fn text_hits_near(&self, time: f64, motion: Option<&ScrollMotion>) -> Vec<ScanHit> {
        hits_near(&self.state.lock().unwrap().text_hits, time, motion)
    }

    /// The face boxes to draw on a published text frame at `time`.
    pub(super) fn face_hits_near(&self, time: f64, motion: Option<&ScrollMotion>) -> Vec<ScanHit> {
        hits_near(&self.state.lock().unwrap().face_hits, time, motion)
    }
}

/// Marks the shared gate's face pass finished when the face scan returns,
/// including on an error path, so the text pass takes over the preview and
/// the whole CPU.
struct FaceFinish<'a>(Option<&'a ScanGate>);

impl Drop for FaceFinish<'_> {
    fn drop(&mut self) {
        if let Some(gate) = self.0 {
            gate.finish_face();
        }
    }
}

/// The other pass's boxes to draw on a published frame at `time`. Only the
/// single sample nearest the frame is used: while the page moves a pass may
/// sample faster than the frame is published, so drawing every hit in the
/// window would stack several boxes at several scroll positions over the same
/// thing. Each hit's rect is moved by the measured scroll from its sample time
/// to the frame and trimmed to the frame; a hit that has left the frame is
/// dropped. The hits arrive in source-time order, so the window is a binary
/// search.
fn hits_near(hits: &[ScanHit], time: f64, motion: Option<&ScrollMotion>) -> Vec<ScanHit> {
    let low = time - SCAN_TEXT_ATTACH_SECONDS - 1e-9;
    let high = time + SCAN_TEXT_ATTACH_SECONDS + 1e-9;
    let start = hits.partition_point(|hit| hit.time < low);
    let end = hits.partition_point(|hit| hit.time <= high);
    let window = &hits[start..end];
    let Some(nearest) = window
        .iter()
        .map(|hit| hit.time)
        .min_by(|a, b| (*a - time).abs().total_cmp(&(*b - time).abs()))
    else {
        return Vec::new();
    };
    // Every hit from one sample shares its exact time.
    window
        .iter()
        .filter(|hit| (hit.time - nearest).abs() <= 1e-12)
        .filter_map(|hit| {
            let rect = match motion.and_then(|motion| motion.displacement(hit.time, time)) {
                Some((dx, dy)) => RedactionRect {
                    left: hit.rect.left + dx,
                    top: hit.rect.top + dy,
                    right: hit.rect.right + dx,
                    bottom: hit.rect.bottom + dy,
                },
                None => hit.rect,
            };
            clamped_to_frame(rect).map(|rect| ScanHit {
                time: hit.time,
                kind: hit.kind,
                rect,
            })
        })
        .collect()
}

/// Drop only frames the scanner already skips, before RGB conversion and
/// the pipe. Keep the original frame numbers for mask and progress timing.
/// Dense runs include the first still frame after motion: the face tracker
/// can start a new still slot there even when it is off the regular grid.
pub(super) struct DecodeGrid {
    stride: usize,
    dense: Vec<(usize, usize)>,
}

impl DecodeGrid {
    pub(super) fn new(
        duration: f64,
        fps: f64,
        stride: f64,
        moving: impl Fn(usize) -> bool,
    ) -> Self {
        let all = Self {
            stride: 1,
            dense: Vec::new(),
        };
        let frames = (duration * fps).ceil() as usize;
        // Fractional grids need the original floating-point slot logic.
        // Bound both planning work and the decoder command line.
        if stride <= 1.0 || stride.fract() != 0.0 || frames > 1_000_000 {
            return all;
        }
        let mut dense: Vec<(usize, usize)> = Vec::new();
        for n in 0..frames {
            if !moving(n) {
                continue;
            }
            if let Some((_, end)) = dense.last_mut().filter(|(_, end)| n <= *end + 1) {
                *end = n + 1;
            } else {
                if dense.len() >= 64 {
                    return all;
                }
                dense.push((n, n + 1));
            }
        }
        Self {
            stride: stride as usize,
            dense,
        }
    }

    pub(super) fn filter(&self) -> String {
        if self.stride == 1 {
            return String::new();
        }
        let mut expr = format!("select='not(mod(n,{}))", self.stride);
        for (start, end) in &self.dense {
            expr.push_str(&format!("+between(n,{start},{end})"));
        }
        // The pipe has no timestamps. Pack frames contiguously so ffmpeg
        // never fills the gaps by duplicating selected frames.
        expr.push_str("',setpts=N,");
        expr
    }

    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let mut runs = self.dense.as_slice();
        (0..).filter(move |&n| {
            while runs.first().is_some_and(|&(_, end)| n > end) {
                runs = &runs[1..];
            }
            n % self.stride == 0 || runs.first().is_some_and(|&(start, _)| n >= start)
        })
    }
}

/// Cores a scan may fill with inference. One logical core is left over on
/// any machine with more than two, so the desktop and the editor's own window
/// always have somewhere to run even while every pool is busy.
pub(super) fn scan_core_count() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
    if cores > 2 {
        cores - 1
    } else {
        cores
    }
}

/// The inference pools for the face pass in a combined scan. Before the text
/// pass finishes the face pass owns half the cores, so the two passes' model
/// work no longer spreads over every core at once. Once the text pass is done
/// the face pass switches to a pool sized for the whole CPU instead of leaving
/// the text pass's half idle. A lone face pass keeps the model library's
/// default pool.
fn face_pools(gate: Option<&ScanGate>) -> Option<(Arc<rten::ThreadPool>, Arc<rten::ThreadPool>)> {
    gate.map(|_| {
        let cores = scan_core_count();
        let threads = cores.div_ceil(2).max(1);
        eprintln!(
            "[apexshot-redact] face pass: {threads} inference threads \
             ({cores} once the text pass is done)"
        );
        let pools = (
            Arc::new(rten::ThreadPool::with_num_threads(threads)),
            Arc::new(rten::ThreadPool::with_num_threads(cores.max(1))),
        );
        priority::lower_pool(&pools.0);
        priority::lower_pool(&pools.1);
        pools
    })
}

#[derive(Clone, Copy)]
struct ScoredRect {
    score: f32,
    rect: RedactionRect,
}

/// One confirmed detection on a track.
#[derive(Clone, Copy)]
struct Detection {
    time: f64,
    rect: RedactionRect,
    score: f32,
}

/// A face followed across frames. Consecutive detections are interpolated
/// into sub-spans at mask-building time, so the exported cover moves with the
/// face instead of freezing on one sample.
struct Track {
    detections: Vec<Detection>,
}

struct ScanOutcome {
    masks: Vec<RedactionMask>,
    frames: usize,
    timings: ScanTimings,
    /// Frames inferred inside a moving range and outside one, and how many of
    /// the moving ones were beyond the still 10 fps rate.
    moving_frames: usize,
    still_frames: usize,
    extra_inferences: usize,
}

/// Cost of the parts of the face pass that live outside the detector.
#[derive(Default, Clone, Copy)]
struct ScanTimings {
    /// Reading decoded frames from ffmpeg, which includes ffmpeg's own decode.
    decode: f64,
    /// Matching detections to tracks and retiring expired tracks.
    tracking: f64,
    /// Turning finished tracks into interpolated redaction spans.
    spans: f64,
}

/// Cost of the three stages inside one detector run.
#[derive(Default, Clone, Copy)]
struct DetectTimings {
    preprocess: f64,
    inference: f64,
    postprocess: f64,
}

/// One progress message from a detector running on its own thread.
enum ScanMessage {
    Face {
        fraction: f64,
        hits: Vec<ScanHit>,
        frame: Option<ScanFrame>,
    },
    Text {
        fraction: f64,
        hits: Vec<ScanHit>,
        frame: Option<ScanFrame>,
    },
}

/// Scan a recording for the requested private content. When both detectors run
/// they execute concurrently and share a single monotonic `0..=1` progress
/// fraction; `progress` receives the hits and the frame the scanner analysed
/// since its previous call. A text failure that leaves face masks intact is
/// reported as a warning instead of discarding them.
pub(crate) fn scan_redactions(
    path: &Path,
    duration: f64,
    targets: ScanTargets,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<ScanReport> {
    anyhow::ensure!(
        duration.is_finite() && duration > 0.0,
        "scanning needs a positive finite video duration"
    );
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("scan cancelled");
    }
    // Both editors call this on a thread of its own. It and every thread the
    // scan starts run below normal priority, as does the model library's
    // shared pool, which a single-target scan uses.
    priority::lower_current_thread();
    priority::lower_pool(rten::thread_pool());

    // Measure the page scroll once and let both passes ride it. A failed
    // measurement only costs the propagation, never the scan.
    let motion = match motion::analyze(path, duration) {
        Ok(motion) => Some(motion),
        Err(error) => {
            eprintln!("[apexshot-redact] motion pass failed: {error}");
            None
        }
    };
    let motion = motion.as_ref();

    let mut masks = Vec::new();
    let mut warning = None;
    if targets.faces && targets.text {
        let (face_masks, text_masks, text_warning) =
            scan_faces_and_text(path, duration, cancel, motion, &mut progress)?;
        masks = face_masks;
        masks.extend(text_masks);
        warning = text_warning;
    } else if targets.faces {
        masks = scan_faces_with_hits(
            path,
            duration,
            cancel,
            None,
            motion,
            None,
            None,
            |fraction, hits, frame| {
                progress(fraction, hits, frame);
            },
        )?;
    } else if targets.text {
        masks = text_scan::scan_text(
            path,
            duration,
            cancel,
            None,
            motion,
            true,
            |fraction, hits, frame| {
                progress(fraction, hits, frame);
            },
        )?;
    }

    progress(1.0, &[], None);
    Ok(ScanReport { masks, warning })
}

/// Run the face and text passes at the same time. Their hits are forwarded as
/// they arrive, the reported fraction is the slower pass's scanned-up-to point,
/// and only the face pass's frames reach the preview so both passes stay on the
/// same moment. A cancelled run stays an error; a text failure that leaves the
/// face masks usable becomes a warning.
fn scan_faces_and_text(
    path: &Path,
    duration: f64,
    cancel: &AtomicBool,
    motion: Option<&ScrollMotion>,
    progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<(Vec<RedactionMask>, Vec<RedactionMask>, Option<String>)> {
    // Two cores leave no share to split: overlapping the passes only makes each
    // one queue behind the other's threads, so run them in turn, each with the
    // whole CPU.
    if scan_core_count() <= 2 {
        return scan_faces_after_text(path, duration, cancel, motion, progress);
    }
    let gate = std::sync::Arc::new(ScanGate::new());
    let (sender, receiver) = std::sync::mpsc::channel::<ScanMessage>();
    std::thread::scope(|scope| {
        let face_sender = sender.clone();
        let face_gate = gate.clone();
        let face = scope.spawn(move || {
            priority::lower_current_thread();
            scan_faces_with_hits(
                path,
                duration,
                cancel,
                Some(face_gate.as_ref()),
                motion,
                None,
                None,
                |fraction, hits, frame| {
                    let _ = face_sender.send(ScanMessage::Face {
                        fraction,
                        hits: hits.to_vec(),
                        frame,
                    });
                },
            )
        });
        let text_sender = sender.clone();
        let text_gate = gate.clone();
        let text = scope.spawn(move || {
            priority::lower_current_thread();
            text_scan::scan_text(
                path,
                duration,
                cancel,
                Some(text_gate.as_ref()),
                motion,
                false,
                |fraction, hits, frame| {
                    let _ = text_sender.send(ScanMessage::Text {
                        fraction,
                        hits: hits.to_vec(),
                        frame,
                    });
                },
            )
        });
        drop(sender);

        let mut face_fraction = None::<f64>;
        let mut text_fraction = None::<f64>;
        let mut reported = 0.0_f64;
        let mut shown = f64::NEG_INFINITY;
        while let Ok(message) = receiver.recv() {
            let (hits, frame) = match message {
                ScanMessage::Face {
                    fraction,
                    hits,
                    frame,
                } => {
                    face_fraction = Some(face_fraction.map_or(fraction, |last| last.max(fraction)));
                    (hits, frame)
                }
                ScanMessage::Text {
                    fraction,
                    hits,
                    frame,
                } => {
                    text_fraction = Some(text_fraction.map_or(fraction, |last| last.max(fraction)));
                    (hits, frame)
                }
            };
            // The two passes hand the preview between them, so a frame can
            // arrive from behind the one already shown; the preview never
            // steps back in time.
            let frame = frame.filter(|frame| frame.time >= shown);
            if let Some(frame) = &frame {
                shown = frame.time;
            }
            let combined = combined_scan_fraction(face_fraction, text_fraction);
            reported = reported.max(combined);
            progress(reported, &hits, frame);
        }

        let face_masks = face
            .join()
            .unwrap_or_else(|_| Err(anyhow!("face scan thread panicked")));
        let text_masks = text
            .join()
            .unwrap_or_else(|_| Err(anyhow!("text scan thread panicked")));
        match (face_masks, text_masks) {
            (Ok(face_masks), Ok(text_masks)) => Ok((face_masks, text_masks, None)),
            (Ok(face_masks), Err(text_error)) => {
                if cancel.load(Ordering::Relaxed) {
                    Err(text_error)
                } else {
                    Ok((face_masks, Vec::new(), Some(text_error.to_string())))
                }
            }
            (Err(face_error), _) => Err(face_error),
        }
    })
}

/// The combined scan on a machine too small to overlap the passes: the text
/// pass runs first and the face pass follows, each on the default full pool.
fn scan_faces_after_text(
    path: &Path,
    duration: f64,
    cancel: &AtomicBool,
    motion: Option<&ScrollMotion>,
    progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<(Vec<RedactionMask>, Vec<RedactionMask>, Option<String>)> {
    let mut warning = None;
    let text_masks = match text_scan::scan_text(
        path,
        duration,
        cancel,
        None,
        motion,
        false,
        |fraction, hits, _| progress(fraction * 0.5, hits, None),
    ) {
        Ok(masks) => masks,
        Err(error) if !cancel.load(Ordering::Relaxed) => {
            warning = Some(error.to_string());
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    let face_masks = scan_faces_with_hits(
        path,
        duration,
        cancel,
        None,
        motion,
        None,
        None,
        |fraction, hits, frame| progress(0.5 + fraction * 0.5, hits, frame),
    )?;
    Ok((face_masks, text_masks, warning))
}

/// Face scanning with the live hit stream the combined scan needs. The model
/// is loaded only for the scan; frames never leave the machine or touch disk.
fn scan_faces_with_hits(
    path: &Path,
    duration: f64,
    cancel: &AtomicBool,
    gate: Option<&ScanGate>,
    motion: Option<&ScrollMotion>,
    mut capture: Option<&mut Vec<(f64, Vec<RedactionRect>)>>,
    mut mask_sizes: Option<&mut Vec<(f64, f64)>>,
    progress: impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<Vec<RedactionMask>> {
    let mut progress = progress;
    let _gate = FaceFinish(gate);
    anyhow::ensure!(
        duration.is_finite() && duration > 0.0,
        "face scanning needs a positive finite video duration"
    );
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("face scan cancelled");
    }

    let metadata = crate::recording::editor::ffmpeg::probe_metadata(path)
        .context("could not read the video dimensions for face scanning")?;
    let mut detector =
        load_face_detector_with_long_side(metadata.width, metadata.height, scan_long_side())?;
    if let Some((pool, full_pool)) = face_pools(gate) {
        detector = detector.with_thread_pools(pool, full_pool);
    }
    let (frame_width, frame_height) = (detector.frame_width, detector.frame_height);
    let decode_fps = source_frame_rate(metadata.frame_rate);
    eprintln!(
        "[apexshot-redact] face pass: decoding {}x{} at {decode_fps:.1} fps, model input {}x{}",
        frame_width,
        frame_height,
        detector.input_width(),
        detector.input_height()
    );
    let grid = DecodeGrid::new(duration, decode_fps, decode_fps * STEP, |n| {
        motion.is_some_and(|m| {
            m.is_moving(n as f64 / decode_fps, MOVING_RANGE_PAD_FRAMES / decode_fps)
        })
    });
    let select = grid.filter();
    let scale = format!(
        "fps={decode_fps}:start_time=0,{select}scale={frame_width}:{frame_height}:flags=bilinear"
    );

    let started = Instant::now();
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
                scale.as_str(),
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start ffmpeg for face scanning")?;

    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("ffmpeg stdout pipe was not captured for face scanning");
        }
    };
    let scan = scan_frames(
        &mut detector,
        &mut stdout,
        &grid,
        duration,
        decode_fps,
        cancel,
        gate,
        motion,
        capture.as_deref_mut(),
        mask_sizes.as_deref_mut(),
        &mut progress,
    );

    let outcome = match scan {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let status = child
        .wait()
        .context("could not wait for ffmpeg after face scanning")?;
    let inferences = detector.inference_count();
    let detect = detector.timings();
    let seconds = started.elapsed().as_secs_f64();
    eprintln!(
        "[apexshot-redact] face pass: {inferences} inferences ({} moving, {} still, {} extra \
         while scrolling) in {seconds:.1}s (decode {:.1}s, preprocess {:.1}s, inference {:.1}s, \
         postprocess+tracking {:.1}s, spans {:.1}s)",
        outcome.moving_frames,
        outcome.still_frames,
        outcome.extra_inferences,
        outcome.timings.decode,
        detect.preprocess,
        detect.inference,
        detect.postprocess + outcome.timings.tracking,
        outcome.timings.spans,
    );
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("face scan cancelled");
    }
    anyhow::ensure!(
        status.success(),
        "ffmpeg failed while decoding video for face scanning"
    );
    anyhow::ensure!(
        outcome.frames > 0,
        "ffmpeg decoded no frames for face scanning"
    );
    progress(1.0, &[], None);
    Ok(outcome.masks)
}

fn scan_frames(
    detector: &mut FaceDetector,
    stdout: &mut ChildStdout,
    grid: &DecodeGrid,
    duration: f64,
    decode_fps: f64,
    cancel: &AtomicBool,
    gate: Option<&ScanGate>,
    motion: Option<&ScrollMotion>,
    mut capture: Option<&mut Vec<(f64, Vec<RedactionRect>)>>,
    mask_sizes: Option<&mut Vec<(f64, f64)>>,
    progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<ScanOutcome> {
    let mut mask_sizes = mask_sizes;
    let frame_bytes = detector.frame_width as usize * detector.frame_height as usize * 3;
    let frames_per_chunk = (READAHEAD_BYTES / frame_bytes.max(1)).clamp(1, MAX_READAHEAD_FRAMES);
    let mut chunk = vec![0u8; frame_bytes * frames_per_chunk];
    let mut tracks: Vec<Track> = Vec::new();
    let mut masks: Vec<RedactionMask> = Vec::new();
    let mut span_count = 0usize;
    let mut frames = 0usize;
    let mut indices = grid.indices();
    let mut previous_rgb = Vec::new();
    let mut previous_detections = Vec::new();
    let mut last_frame_time = f64::NEG_INFINITY;
    let mut timings = ScanTimings::default();
    let mut retired_confirmed = 0usize;
    // Slot number on the 10 fps still grid, so a slower decoded stream never
    // infers the same still slot twice.
    let mut last_still_slot = i64::MIN;
    let mut moving_baseline_slot = i64::MIN;
    let mut moving_frames = 0usize;
    let mut still_frames = 0usize;
    let mut moving_baseline = 0usize;
    // Source frame duration; spans snap to this grid so a mask switches on a
    // frame boundary rather than inside a frame.
    let frame_step = 1.0 / decode_fps;
    let moving_pad = MOVING_RANGE_PAD_FRAMES * frame_step;

    loop {
        // Read one batch before inferring any of it, so ffmpeg is not decoding
        // while the model runs.
        let mut buffered = 0usize;
        while buffered < frames_per_chunk {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("face scan cancelled");
            }
            let start = buffered * frame_bytes;
            let read_started = Instant::now();
            let read = read_frame(stdout, &mut chunk[start..start + frame_bytes], cancel);
            timings.decode += read_started.elapsed().as_secs_f64();
            match read? {
                FrameRead::EndBeforeFrame => break,
                FrameRead::Frame => buffered += 1,
            }
        }
        if buffered == 0 {
            break;
        }

        for index in 0..buffered {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("face scan cancelled");
            }
            frames += 1;
            let t = indices.next().expect("infinite decode grid") as f64 / decode_fps;
            if t >= duration {
                // Decode to the end so ffmpeg finishes normally, but never
                // infer or create a span outside the recording's duration.
                continue;
            }
            // Detect on every native frame inside a moving range and on the
            // 10 fps grid while the page is still. One uncovered frame is
            // enough to leak a face when playback is slowed down, so motion
            // coverage outranks the inference cost.
            let moving = motion.is_some_and(|motion| motion.is_moving(t, moving_pad));
            if moving {
                // Count what the still 10 fps rule would have inferred inside
                // the moving range, so the pass can log the extra cost.
                let baseline_slot = still_slot(t);
                if baseline_slot != moving_baseline_slot {
                    moving_baseline_slot = baseline_slot;
                    moving_baseline += 1;
                }
                moving_frames += 1;
            } else {
                let slot = still_slot(t);
                if slot == last_still_slot {
                    continue;
                }
                last_still_slot = slot;
                still_frames += 1;
            }
            // Retire tracks that can no longer be matched before spending time
            // on this frame's detections; this keeps the active list short.
            let tracking_started = Instant::now();
            retired_confirmed += finalize_expired_tracks(
                &mut tracks,
                t,
                duration,
                motion,
                frame_step,
                &mut masks,
                &mut span_count,
                mask_sizes.as_deref_mut(),
            )?;
            timings.tracking += tracking_started.elapsed().as_secs_f64();
            let start = index * frame_bytes;
            let rgb = &chunk[start..start + frame_bytes];
            // The text pass running out means its half of the cores is free;
            // the rest of the face work takes the whole CPU.
            detector.set_whole_cpu(gate.is_some_and(ScanGate::text_finished));
            // Only reuse identical model inputs, including for negative
            // results. Tracking and publication still see every sample.
            if previous_rgb.as_slice() != rgb {
                previous_detections = detector.detect(rgb)?;
                previous_rgb.clear();
                previous_rgb.extend_from_slice(rgb);
            }
            let detections = previous_detections.clone();
            if let Some(capture) = capture.as_deref_mut() {
                capture.push((
                    t,
                    detections
                        .iter()
                        .filter(|detection| detection.score >= SCORE_MIN)
                        .map(|detection| detection.rect)
                        .collect(),
                ));
            }
            // One hit per confident detection for the live lane. The mask
            // itself is rebuilt from the tracks below with interpolated
            // sub-spans, low-score continuations included.
            let hits: Vec<ScanHit> = detections
                .iter()
                .filter(|detection| detection.score >= SCORE_MIN)
                .map(|detection| ScanHit {
                    time: t,
                    kind: RedactionKind::Face,
                    rect: padded(detection.rect),
                })
                .collect();
            let tracking_started = Instant::now();
            update_tracks(&mut tracks, detections, t, motion);
            timings.tracking += tracking_started.elapsed().as_secs_f64();
            // Distinct faces, not detections: every track that has met the
            // mask confirmation rule counts once.
            let counts = ScanCounts {
                faces: retired_confirmed
                    + tracks.iter().filter(|track| track_confirmed(track)).count(),
                texts: gate.map_or(0, ScanGate::text_count),
            };
            if let Some(gate) = gate {
                gate.face_sampled(t, &hits, counts.faces);
            }
            // Publish the frame the scanner is reading, at a bounded rate, with
            // the boxes found on it, unless the text pass is further behind and
            // shows its own frame. Private text close to this moment rides
            // along from the text pass.
            let publishes = gate.is_none_or(|gate| gate.face_publishes(t));
            let frame = if publishes && t - last_frame_time >= SCAN_FRAME_MIN_INTERVAL - 1e-9 {
                last_frame_time = t;
                let mut boxes: Vec<(RedactionKind, RedactionRect)> =
                    hits.iter().map(|hit| (hit.kind, hit.rect)).collect();
                if let Some(gate) = gate {
                    boxes.extend(
                        gate.text_hits_near(t, motion)
                            .into_iter()
                            .map(|hit| (hit.kind, hit.rect)),
                    );
                }
                build_scan_frame(
                    rgb,
                    detector.frame_width,
                    detector.frame_height,
                    t,
                    boxes,
                    counts,
                )
            } else {
                None
            };
            progress((t / duration).clamp(0., 1.), &hits, frame);
        }
        if buffered < frames_per_chunk {
            break;
        }
    }

    for track in tracks.drain(..) {
        let spans_started = Instant::now();
        finalize_track(
            track,
            duration,
            motion,
            frame_step,
            &mut masks,
            &mut span_count,
            mask_sizes.as_deref_mut(),
        )?;
        timings.spans += spans_started.elapsed().as_secs_f64();
    }
    Ok(ScanOutcome {
        masks,
        frames,
        timings,
        moving_frames,
        still_frames,
        extra_inferences: moving_frames.saturating_sub(moving_baseline),
    })
}

enum FrameRead {
    Frame,
    EndBeforeFrame,
}

fn read_frame(
    stdout: &mut ChildStdout,
    rgb: &mut [u8],
    cancel: &AtomicBool,
) -> anyhow::Result<FrameRead> {
    let mut filled = 0usize;
    while filled < rgb.len() {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("face scan cancelled");
        }
        match stdout.read(&mut rgb[filled..]) {
            Ok(0) if filled == 0 => return Ok(FrameRead::EndBeforeFrame),
            Ok(0) => anyhow::bail!("ffmpeg ended the video stream inside a frame"),
            Ok(read) => filled += read,
            Err(error) => return Err(error).context("could not read ffmpeg scan frames"),
        }
    }
    Ok(FrameRead::Frame)
}

/// The face detector for one scan: the loaded model, the decoded frame size,
/// the padded input tensor, and the per-stage timings so the scan can report
/// where its time went.
struct FaceDetector {
    model: rten::Model,
    input_id: rten::NodeId,
    output_ids: [rten::NodeId; 9],
    frame_width: u32,
    frame_height: u32,
    input: NdTensor<f32, 4>,
    /// Where inference runs. The default is the model library's global pool;
    /// a combined scan overrides it with the face pass's own bounded pool.
    run_options: rten::RunOptions,
    /// Pool used once the text pass has finished and the whole CPU is free.
    full_run_options: rten::RunOptions,
    /// Whether this inference should use the whole-CPU pool.
    use_full_pool: bool,
    inferences: usize,
    timings: DetectTimings,
    /// The same model on the GPU, when one is available.
    gpu: Option<GpuSession>,
}

impl FaceDetector {
    fn new(
        model: rten::Model,
        input_id: rten::NodeId,
        output_ids: [rten::NodeId; 9],
        frame_width: u32,
        frame_height: u32,
    ) -> Self {
        let frame_width = frame_width.max(1);
        let frame_height = frame_height.max(1);
        let (input_width, input_height) = model_input_dimensions(frame_width, frame_height);
        let input = NdTensor::<f32, 4>::zeros([1, 3, input_height as usize, input_width as usize]);
        Self {
            model,
            input_id,
            output_ids,
            frame_width,
            frame_height,
            input,
            run_options: rten::RunOptions::default(),
            full_run_options: rten::RunOptions::default(),
            use_full_pool: false,
            inferences: 0,
            timings: DetectTimings::default(),
            gpu: None,
        }
    }

    /// Run inference on the face pass's share of the cores while the text pass
    /// runs, and on `full` once the text pass has finished.
    fn with_thread_pools(
        mut self,
        pool: Arc<rten::ThreadPool>,
        full: Arc<rten::ThreadPool>,
    ) -> Self {
        self.run_options = rten::RunOptions::default().with_thread_pool(Some(pool));
        self.full_run_options = rten::RunOptions::default().with_thread_pool(Some(full));
        self
    }

    /// Select the whole-CPU pool for the next inference.
    fn set_whole_cpu(&mut self, whole_cpu: bool) {
        self.use_full_pool = whole_cpu;
    }

    fn input_width(&self) -> usize {
        self.input.shape()[3]
    }

    fn input_height(&self) -> usize {
        self.input.shape()[2]
    }

    /// Inferences run so far.
    fn inference_count(&self) -> usize {
        self.inferences
    }

    /// Time spent in each stage so far.
    fn timings(&self) -> DetectTimings {
        self.timings
    }

    /// One inference on the whole decoded frame, decoded at the three output
    /// strides. Detections are in full-frame normalized coordinates.
    fn detect(&mut self, rgb: &[u8]) -> anyhow::Result<Vec<ScoredRect>> {
        let started = Instant::now();
        self.fill_input(rgb);
        self.timings.preprocess += started.elapsed().as_secs_f64();

        let started = Instant::now();
        let shape = self.input.shape();
        let gpu_outputs = match (&self.gpu, self.input.data()) {
            (Some(gpu), Some(data)) => gpu.run(&shape, data, &FACE_OUTPUT_NAMES),
            _ => None,
        };
        let tensors: Vec<NdTensor<f32, 3>> = match gpu_outputs {
            Some(outputs) => outputs
                .into_iter()
                .map(|(shape, values)| match shape.as_slice() {
                    &[a, b, c] => Ok(NdTensor::from_data([a, b, c], values)),
                    other => Err(anyhow!("unexpected face output shape {other:?}")),
                })
                .collect::<anyhow::Result<_>>()?,
            None => {
                let run_options = if self.use_full_pool {
                    self.full_run_options.clone()
                } else {
                    self.run_options.clone()
                };
                self.model
                    .run_n(
                        vec![(self.input_id, self.input.view().into())],
                        self.output_ids,
                        Some(run_options),
                    )
                    .context("face detection inference failed")?
                    .into_iter()
                    .map(|output| {
                        output
                            .try_into()
                            .map_err(|error| anyhow!("unexpected face output tensor rank: {error}"))
                    })
                    .collect::<anyhow::Result<_>>()?
            }
        };
        anyhow::ensure!(
            tensors.len() == FACE_OUTPUT_NAMES.len(),
            "the face model returned {} outputs",
            tensors.len()
        );
        self.inferences += 1;
        self.timings.inference += started.elapsed().as_secs_f64();

        let started = Instant::now();
        let mut candidates = Vec::new();
        for (level, stride) in [8usize, 16, 32].into_iter().enumerate() {
            let rows = self.input_height() / stride;
            let columns = self.input_width() / stride;
            collect_yunet_candidates(
                &tensors[level],
                &tensors[3 + level],
                &tensors[6 + level],
                stride,
                rows,
                columns,
                self.frame_width,
                self.frame_height,
                &mut candidates,
            )?;
        }
        let detections = merge_detections(candidates);
        self.timings.postprocess += started.elapsed().as_secs_f64();
        Ok(detections)
    }

    /// Fill the content area with the frame in BGR order and `0..=255` values.
    /// The border stays zero from allocation, which is the black padding the
    /// model's output grid expects. Model pixels map 1:1 to decoded pixels.
    fn fill_input(&mut self, rgb: &[u8]) {
        let input_width = self.input.shape()[3];
        let plane = input_width * self.input.shape()[2];
        let Some(data) = self.input.data_mut() else {
            return;
        };
        let frame_width = self.frame_width as usize;
        let frame_height = self.frame_height as usize;
        for y in 0..frame_height {
            let source_row = y * frame_width * 3;
            let target_row = y * input_width;
            for x in 0..frame_width {
                let source = source_row + x * 3;
                let target = target_row + x;
                data[target] = f32::from(rgb[source + 2]);
                data[target + plane] = f32::from(rgb[source + 1]);
                data[target + 2 * plane] = f32::from(rgb[source]);
            }
        }
    }
}

/// Load the bundled model into a detector for a source frame of this size,
/// decoding the long side to [`MODEL_LONG_SIDE`].
#[cfg(test)]
fn load_face_detector(source_width: u32, source_height: u32) -> anyhow::Result<FaceDetector> {
    load_face_detector_with_long_side(source_width, source_height, MODEL_LONG_SIDE)
}

/// Load the bundled model into a detector decoding the long side to
/// `long_side`. The shipped scan and the validators' ground truth pass
/// [`MODEL_LONG_SIDE`]; only the test-only scan override changes it.
fn load_face_detector_with_long_side(
    source_width: u32,
    source_height: u32,
    long_side: u32,
) -> anyhow::Result<FaceDetector> {
    let (frame_width, frame_height) =
        face_frame_dimensions_with_long_side(source_width, source_height, long_side);
    let model = rten::Model::load_static_slice(MODEL)
        .context("could not load the bundled face detection model")?;
    let input_id = model
        .node_id("input")
        .context("the face detection model has no input node")?;
    let output_id = |name: &str| {
        model
            .node_id(name)
            .with_context(|| format!("the face detection model has no {name} node"))
    };
    let output_ids = [
        output_id("cls_8")?,
        output_id("cls_16")?,
        output_id("cls_32")?,
        output_id("obj_8")?,
        output_id("obj_16")?,
        output_id("obj_32")?,
        output_id("bbox_8")?,
        output_id("bbox_16")?,
        output_id("bbox_32")?,
    ];
    let mut detector = FaceDetector::new(model, input_id, output_ids, frame_width, frame_height);
    detector.gpu = GpuSession::load(MODEL, "face model");
    Ok(detector)
}

/// Long side the face scan's detector decodes to. The shipped path always uses
/// [`MODEL_LONG_SIDE`]; a library test may lower it with
/// `APEXSHOT_REDACT_FACE_LONG_SIDE` to measure scan speed, and the validation
/// ground truth stays at [`MODEL_LONG_SIDE`] so the two never share the
/// override.
fn scan_long_side() -> u32 {
    #[cfg(test)]
    {
        if let Some(side) = face_long_side_override() {
            return side;
        }
    }
    MODEL_LONG_SIDE
}

/// `APEXSHOT_REDACT_FACE_LONG_SIDE` for measurement runs only. Values below
/// the model's smallest output stride are ignored.
#[cfg(test)]
fn face_long_side_override() -> Option<u32> {
    std::env::var("APEXSHOT_REDACT_FACE_LONG_SIDE")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|side| *side >= MODEL_MULTIPLE)
}

/// Frame rate the face pass decodes at: the source's own rate, because every
/// native frame inside a moving range is detected. A missing or implausible
/// rate falls back to the default so selection and span snapping still work.
fn source_frame_rate(frame_rate: f64) -> f64 {
    if frame_rate.is_finite() && frame_rate > 0.0 {
        frame_rate.clamp(1.0, 240.0)
    } else {
        crate::recording::editor::model::DEFAULT_FRAME_RATE
    }
}

/// Decode dimensions: the long side is [`MODEL_LONG_SIDE`], source aspect kept,
/// both dimensions even for the decoder's chroma planes.
#[cfg(test)]
fn face_frame_dimensions(width: u32, height: u32) -> (u32, u32) {
    face_frame_dimensions_with_long_side(width, height, MODEL_LONG_SIDE)
}

/// Decode dimensions for a given long side, keeping the source aspect and both
/// dimensions even for the decoder's chroma planes.
fn face_frame_dimensions_with_long_side(width: u32, height: u32, long_side: u32) -> (u32, u32) {
    let width = width.max(1);
    let height = height.max(1);
    let long_side = long_side.max(1);
    let scale = f64::from(long_side) / f64::from(width.max(height));
    let scaled_width = (f64::from(width) * scale).round() as u32;
    let scaled_height = (f64::from(height) * scale).round() as u32;
    (even_dimension(scaled_width), even_dimension(scaled_height))
}

fn even_dimension(value: u32) -> u32 {
    ((value.max(2) / 2) * 2).max(2)
}

/// The padded model input size: the decoded frame rounded up to the next
/// multiple of [`MODEL_MULTIPLE`] on each axis.
fn model_input_dimensions(frame_width: u32, frame_height: u32) -> (u32, u32) {
    (
        pad_to_multiple(frame_width.max(1)),
        pad_to_multiple(frame_height.max(1)),
    )
}

fn pad_to_multiple(value: u32) -> u32 {
    value.max(1).div_ceil(MODEL_MULTIPLE) * MODEL_MULTIPLE
}

/// Decode one stride's outputs into full-frame candidates. `cls`, `obj` and
/// `bbox` are `[1, rows * columns, 1]`, `[1, rows * columns, 1]` and
/// `[1, rows * columns, 4]`; box coordinates are model pixels and are mapped
/// 1:1 onto the decoded frame, with anything in the padding clamped away.
#[allow(clippy::too_many_arguments)]
fn collect_yunet_candidates(
    cls: &NdTensor<f32, 3>,
    obj: &NdTensor<f32, 3>,
    bbox: &NdTensor<f32, 3>,
    stride: usize,
    rows: usize,
    columns: usize,
    frame_width: u32,
    frame_height: u32,
    candidates: &mut Vec<ScoredRect>,
) -> anyhow::Result<()> {
    let expected = rows * columns;
    anyhow::ensure!(
        cls.shape() == [1, expected, 1],
        "the face model returned unexpected class shape {:?} for stride {stride}",
        cls.shape()
    );
    anyhow::ensure!(
        obj.shape() == [1, expected, 1],
        "the face model returned unexpected objectness shape {:?} for stride {stride}",
        obj.shape()
    );
    anyhow::ensure!(
        bbox.shape() == [1, expected, 4],
        "the face model returned unexpected box shape {:?} for stride {stride}",
        bbox.shape()
    );
    let frame_width = f64::from(frame_width.max(1));
    let frame_height = f64::from(frame_height.max(1));
    let stride = stride as f64;
    let classes = cls.to_contiguous();
    let objects = obj.to_contiguous();
    let classes = classes.data();
    let objects = objects.data();
    for row in 0..rows {
        for column in 0..columns {
            let cell = row * columns + column;
            let class = classes[cell].clamp(0.0, 1.0);
            let objectness = objects[cell].clamp(0.0, 1.0);
            let score = (class * objectness).sqrt();
            if !score.is_finite() || score < SCORE_KEEP {
                continue;
            }
            let center_x = (column as f64 + f64::from(bbox[[0, cell, 0]])) * stride;
            let center_y = (row as f64 + f64::from(bbox[[0, cell, 1]])) * stride;
            let width = f64::from(bbox[[0, cell, 2]]).exp() * stride;
            let height = f64::from(bbox[[0, cell, 3]]).exp() * stride;
            if !(center_x.is_finite()
                && center_y.is_finite()
                && width.is_finite()
                && height.is_finite())
            {
                continue;
            }
            let Some(rect) = RedactionRect::from_corners(
                (
                    (center_x - width / 2.0) / frame_width,
                    (center_y - height / 2.0) / frame_height,
                ),
                (
                    (center_x + width / 2.0) / frame_width,
                    (center_y + height / 2.0) / frame_height,
                ),
            ) else {
                continue;
            };
            candidates.push(ScoredRect { score, rect });
        }
    }
    Ok(())
}

/// Score-ordered NMS plus containment across the three strides, so the same
/// face reported at two strides is not counted twice.
fn merge_detections(mut candidates: Vec<ScoredRect>) -> Vec<ScoredRect> {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut accepted: Vec<ScoredRect> = Vec::new();
    for candidate in candidates {
        let area = rect_area(candidate.rect).max(1e-12);
        let duplicate = accepted.iter().any(|existing| {
            iou(existing.rect, candidate.rect) > NMS_IOU
                || intersection_area(existing.rect, candidate.rect) / area > CONTAINMENT_SUPPRESS
        });
        if duplicate {
            continue;
        }
        accepted.push(candidate);
        if accepted.len() >= MAX_FACES_PER_FRAME {
            break;
        }
    }
    accepted
}

/// Match against the rect the measured scroll places the face at. The centre
/// gate rejects a copy of the same face elsewhere on a page that repeats its
/// thumbnails, which would otherwise leave a mask offset from the real face.
fn scroll_match_quality(predicted: RedactionRect, detection: RedactionRect) -> Option<f64> {
    if !same_size(predicted, detection) {
        return None;
    }
    let (predicted_x, predicted_y) = rect_center(predicted);
    let (detection_x, detection_y) = rect_center(detection);
    let distance =
        ((predicted_x - detection_x).powi(2) + (predicted_y - detection_y).powi(2)).sqrt();
    let larger_side = (detection.right - detection.left)
        .max(detection.bottom - detection.top)
        .max(1e-9);
    let limit = MATCH_CENTER_SIDES * larger_side;
    if distance > limit {
        return None;
    }
    Some(2.0 + iou(predicted, detection) + (1.0 - distance / limit))
}

/// Match one detection against a track's constant-velocity prediction. `None`
/// means the detection is a different face. Used only when the measured
/// scroll cannot place the face, such as across a cut.
fn match_quality(predicted: RedactionRect, detection: RedactionRect) -> Option<f64> {
    if !same_size(predicted, detection) {
        return None;
    }
    let overlap = iou(predicted, detection);
    if overlap >= TRACK_IOU {
        return Some(2.0 + overlap);
    }
    let (predicted_x, predicted_y) = rect_center(predicted);
    let (detection_x, detection_y) = rect_center(detection);
    let distance =
        ((predicted_x - detection_x).powi(2) + (predicted_y - detection_y).powi(2)).sqrt();
    let larger_side = (detection.right - detection.left)
        .max(detection.bottom - detection.top)
        .max(1e-9);
    let limit = MATCH_DISTANCE_SIDES * larger_side;
    if distance < limit {
        Some(1.0 + (1.0 - distance / limit).clamp(0.0, 1.0))
    } else {
        None
    }
}

fn same_size(a: RedactionRect, b: RedactionRect) -> bool {
    let width_a = (a.right - a.left).max(1e-9);
    let height_a = (a.bottom - a.top).max(1e-9);
    let width_b = (b.right - b.left).max(1e-9);
    let height_b = (b.bottom - b.top).max(1e-9);
    let width_ratio = width_b / width_a;
    let height_ratio = height_b / height_a;
    (MIN_SIZE_RATIO..=MAX_SIZE_RATIO).contains(&width_ratio)
        && (MIN_SIZE_RATIO..=MAX_SIZE_RATIO).contains(&height_ratio)
}

impl Track {
    fn last_time(&self) -> f64 {
        self.detections
            .last()
            .map_or(f64::NEG_INFINITY, |detection| detection.time)
    }

    /// The rect matching should compare against. The measured scroll moves the
    /// last detection exactly, which stays right when the page reverses; the
    /// constant-velocity prediction is only the fallback when that measure is
    /// unavailable, such as across a cut.
    fn matching_prediction(
        &self,
        time: f64,
        motion: Option<&ScrollMotion>,
    ) -> (RedactionRect, bool) {
        let last = self
            .detections
            .last()
            .expect("a track always holds a detection");
        if let Some(motion) = motion {
            // The measured-scroll gate exists to stop a scrolling page from
            // linking a face to a repeated thumbnail of itself. While the page
            // is still it would instead break faces moving inside a playing
            // video, so only use it when the page is actually scrolling.
            if motion.has_scroll(last.time, time) {
                if let Some(moved) = motion.propagate(last.rect, last.time, time) {
                    return (moved, true);
                }
            }
        }
        (self.predict(time), false)
    }

    /// Constant-velocity prediction from the track's last two detections.
    fn predict(&self, time: f64) -> RedactionRect {
        let last = self
            .detections
            .last()
            .expect("a track always holds a detection");
        if self.detections.len() < 2 {
            return last.rect;
        }
        let previous = &self.detections[self.detections.len() - 2];
        let (velocity_x, velocity_y) = velocity_between(previous, last);
        let elapsed = time - last.time;
        RedactionRect {
            left: last.rect.left + velocity_x * elapsed,
            top: last.rect.top + velocity_y * elapsed,
            right: last.rect.right + velocity_x * elapsed,
            bottom: last.rect.bottom + velocity_y * elapsed,
        }
    }
}

fn velocity_between(a: &Detection, b: &Detection) -> (f64, f64) {
    let elapsed = b.time - a.time;
    if elapsed <= 1e-9 {
        return (0.0, 0.0);
    }
    let (ax, ay) = rect_center(a.rect);
    let (bx, by) = rect_center(b.rect);
    ((bx - ax) / elapsed, (by - ay) / elapsed)
}

fn rect_center(rect: RedactionRect) -> (f64, f64) {
    (
        (rect.left + rect.right) / 2.0,
        (rect.top + rect.bottom) / 2.0,
    )
}

/// Whether `APEXSHOT_REDACT_DEBUG` asks for every face detection to be logged
/// with its time, score and the track it joined.
fn debug_faces() -> bool {
    static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEBUG.get_or_init(|| {
        std::env::var_os("APEXSHOT_REDACT_DEBUG")
            .is_some_and(|value| value != "0" && !value.is_empty())
    })
}

/// Greedily assign detections (already score-ordered by NMS) to the best
/// unclaimed track, or start a new one.
fn update_tracks(
    tracks: &mut Vec<Track>,
    detections: Vec<ScoredRect>,
    time: f64,
    motion: Option<&ScrollMotion>,
) {
    let mut claimed = vec![false; tracks.len()];
    for detection in detections {
        let rect = detection.rect;
        let mut best: Option<(usize, f64)> = None;
        for (index, track) in tracks.iter().enumerate() {
            if claimed[index] || time - track.last_time() > MAX_MISS_SECONDS + 1e-9 {
                continue;
            }
            let (predicted, measured) = track.matching_prediction(time, motion);
            let quality = if measured {
                scroll_match_quality(predicted, rect)
            } else {
                match_quality(predicted, rect)
            };
            if let Some(quality) = quality {
                if best.map_or(true, |(_, best_quality)| quality > best_quality) {
                    best = Some((index, quality));
                }
            }
        }
        if debug_faces() {
            eprintln!(
                "[apexshot-redact] face t={time:.3} score={:.2} track={} rect=({:.3},{:.3},{:.3},{:.3})",
                detection.score,
                best.map_or_else(|| format!("new#{}", tracks.len()), |(index, _)| index.to_string()),
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
            );
        }
        if let Some((index, _)) = best {
            claimed[index] = true;
            tracks[index].detections.push(Detection {
                time,
                rect,
                score: detection.score,
            });
        } else {
            tracks.push(Track {
                detections: vec![Detection {
                    time,
                    rect,
                    score: detection.score,
                }],
            });
            claimed.push(true);
        }
    }
}

/// Turn one finished track into a mask when the confirmation rule allows it.
/// `sizes`, when given, receives the padded median detection size of each mask
/// pushed, in the same order, for the validator's stretch metric.
fn finalize_track(
    track: Track,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    masks: &mut Vec<RedactionMask>,
    span_count: &mut usize,
    sizes: Option<&mut Vec<(f64, f64)>>,
) -> anyhow::Result<()> {
    if !track_confirmed(&track) {
        return Ok(());
    }
    let spans = track_spans(&track, duration, motion, frame_step, span_count)?;
    if !spans.is_empty() {
        if let Some(sizes) = sizes {
            sizes.push(track_reference_size(&track));
        }
        masks.push(RedactionMask {
            kind: RedactionKind::Face,
            spans,
        });
    }
    Ok(())
}

/// Largest padded width and height among a track's detections: the box a span
/// of that track may legitimately reach. A span bigger than this is stretched:
/// it grew past every face the track ever saw.
fn track_reference_size(track: &Track) -> (f64, f64) {
    let largest = |values: Vec<f64>| values.into_iter().fold(0.0_f64, f64::max);
    let widths: Vec<f64> = track
        .detections
        .iter()
        .map(|detection| (detection.rect.right - detection.rect.left) * (1.0 + 2.0 * PADDING))
        .collect();
    let heights: Vec<f64> = track
        .detections
        .iter()
        .map(|detection| (detection.rect.bottom - detection.rect.top) * (1.0 + 2.0 * PADDING))
        .collect();
    (largest(widths), largest(heights))
}

/// Move tracks that have missed the matching window out of the active list and
/// finalize them. They can no longer be extended, so their spans are complete.
fn finalize_expired_tracks(
    tracks: &mut Vec<Track>,
    time: f64,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    masks: &mut Vec<RedactionMask>,
    span_count: &mut usize,
    mut sizes: Option<&mut Vec<(f64, f64)>>,
) -> anyhow::Result<usize> {
    if tracks
        .iter()
        .all(|track| time - track.last_time() <= MAX_MISS_SECONDS + 1e-9)
    {
        return Ok(0);
    }
    let mut active = Vec::with_capacity(tracks.len());
    let mut retired = 0usize;
    for track in tracks.drain(..) {
        if time - track.last_time() > MAX_MISS_SECONDS + 1e-9 {
            if track_confirmed(&track) {
                retired += 1;
            }
            finalize_track(
                track,
                duration,
                motion,
                frame_step,
                masks,
                span_count,
                sizes.as_deref_mut(),
            )?;
        } else {
            active.push(track);
        }
    }
    *tracks = active;
    Ok(retired)
}

fn track_confirmed(track: &Track) -> bool {
    // Safety over prettiness: even a face seen confidently on one native
    // frame gets a mask. A track that fast motion or a cut breaks into single
    // frames must still cover each of those frames, or slowing playback
    // reveals the face. Low-score detections only extend a confirmed face.
    track
        .detections
        .iter()
        .any(|detection| detection.score >= SCORE_MIN)
}

/// Build ordered, non-overlapping spans for one track.
///
/// Every span covers exactly one native frame and carries the rect at the
/// frame it starts on; rects of different times are never unioned. Each
/// detection's box is first grown to a steady size, so detector wobble cannot
/// make the visible mask breathe while the page scrolls. Between two
/// detections whose scroll is measured the box holds that steady size and
/// rides the measured offset, with its page-space centre interpolated between
/// the two detections. Lead, tail and in-between frames are trimmed to the
/// page after padding, so a face revealed at the edge of the page grows
/// instead of stretching into a column.
fn track_spans(
    track: &Track,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    span_count: &mut usize,
) -> anyhow::Result<Vec<RedactionSpan>> {
    let mut spans = Vec::new();
    let detections = steady_track(&track.detections, motion);
    let first = detections
        .first()
        .copied()
        .expect("a track always holds a detection");
    let last = detections
        .last()
        .copied()
        .expect("a track always holds a detection");

    // Lead: strictly the frames before the first detection frame, drawn with
    // the steady box.
    let first_box = first.rect;
    let first_page = page_if_inside(motion, first.raw.rect, first.raw.time);
    let mut lead = motion
        .map(|motion| {
            motion.lead_spans_capped(
                first_box,
                first.raw.time,
                duration,
                false,
                span_area_cap(first_box),
            )
        })
        .unwrap_or_default();
    if lead.is_empty() && first.raw.time > 0.0 {
        let lead_velocity = if detections.len() >= 2 {
            velocity_between(&detections[0].raw, &detections[1].raw)
        } else {
            (0.0, 0.0)
        };
        lead = fallback_extension(
            first_box,
            first.raw.time,
            duration,
            frame_step,
            motion,
            false,
            lead_velocity,
        );
    }
    for (start, end, rect) in lead {
        let rect = capped_area(rect, span_area_cap(first_box));
        push_subspan(
            &mut spans, start, end, rect, first_page, duration, span_count,
        )?;
    }

    for index in 0..detections.len().saturating_sub(1) {
        let a = &detections[index];
        let b = &detections[index + 1];
        match motion.filter(|motion| motion.has_scroll(a.raw.time, b.raw.time)) {
            Some(motion) => {
                steady_subspans(&mut spans, a, b, motion, duration, frame_step, span_count)?
            }
            None => gap_subspans(&mut spans, a, b, motion, duration, frame_step, span_count)?,
        }
    }

    // Tail: the last detection frame, then the frames that follow it, drawn
    // with the last steady box.
    let last_box = last.rect;
    let last_page = page_if_inside(motion, last.raw.rect, last.raw.time);
    let mut tail = motion
        .map(|motion| {
            motion.lead_spans_capped(
                last_box,
                last.raw.time,
                duration,
                true,
                span_area_cap(last_box),
            )
        })
        .unwrap_or_default();
    if tail.is_empty() && last.raw.time < duration {
        let tail_velocity = if detections.len() >= 2 {
            velocity_between(
                &detections[detections.len() - 2].raw,
                &detections[detections.len() - 1].raw,
            )
        } else {
            (0.0, 0.0)
        };
        tail = fallback_extension(
            last_box,
            last.raw.time,
            duration,
            frame_step,
            motion,
            true,
            tail_velocity,
        );
    }
    for (start, end, rect) in tail {
        let rect = capped_area(rect, span_area_cap(last_box));
        push_subspan(
            &mut spans, start, end, rect, last_page, duration, span_count,
        )?;
    }
    // Snap to source frame boundaries, then emit the one-frame margins at each
    // end at their own positions rather than copying a neighbour's stale rect.
    align_face_spans(&mut spans, duration, frame_step, motion);
    Ok(spans)
}

/// One detection with the box the masks actually draw: its raw rect grown to
/// a steady size that still contains it.
#[derive(Clone, Copy)]
struct SteadyFace {
    raw: Detection,
    rect: RedactionRect,
}

/// Grow every detection to a size that stays steady across the track.
///
/// The target is the 95th percentile of width and height over the track's
/// detections, ignoring detections cut off by a page edge when at least three
/// others remain. A box only grows, so it always contains its detection, and
/// grows no more than [`STEADY_GROWTH_LIMIT`] times its own size unless a page
/// edge hides part of the face. A face that is really resizing (a playing
/// video that zooms) uses the same percentile over a sliding window instead of
/// the whole track. The page-space centre is then smoothed across confident
/// scroll links, and the box shifted just enough to keep containing the raw
/// detection.
fn steady_track(detections: &[Detection], motion: Option<&ScrollMotion>) -> Vec<SteadyFace> {
    let pages: Vec<Option<RedactionRect>> = detections
        .iter()
        .map(|detection| motion.and_then(|motion| motion.page_at(detection.time)))
        .collect();
    let cut: Vec<bool> = detections
        .iter()
        .zip(&pages)
        .map(|(detection, page)| {
            page.is_some_and(|page| detection_touches_page_edge(detection.rect, page))
        })
        .collect();
    let uncut: Vec<usize> = (0..detections.len()).filter(|&index| !cut[index]).collect();
    let sample = if uncut.len() >= 3 {
        uncut.clone()
    } else {
        (0..detections.len()).collect()
    };
    let widths = |indices: &[usize]| -> Vec<f64> {
        indices
            .iter()
            .map(|&index| detections[index].rect.right - detections[index].rect.left)
            .collect()
    };
    let heights = |indices: &[usize]| -> Vec<f64> {
        indices
            .iter()
            .map(|&index| detections[index].rect.bottom - detections[index].rect.top)
            .collect()
    };
    let global_width = percentile(&widths(&sample), STEADY_TARGET_PERCENT);
    let global_height = percentile(&heights(&sample), STEADY_TARGET_PERCENT);
    let base_width = percentile(&widths(&sample), STEADY_BASE_PERCENT);
    let base_height = percentile(&heights(&sample), STEADY_BASE_PERCENT);
    let resizing = global_width > STEADY_ZOOM_RATIO * base_width.max(1e-9)
        || global_height > STEADY_ZOOM_RATIO * base_height.max(1e-9);

    let mut faces = Vec::with_capacity(detections.len());
    for (index, raw) in detections.iter().copied().enumerate() {
        let (target_width, target_height) = if resizing {
            let window: Vec<usize> = uncut
                .iter()
                .copied()
                .filter(|&member| {
                    (detections[member].time - raw.time).abs() <= STEADY_WINDOW_SECONDS
                })
                .collect();
            let window = if window.len() >= 3 {
                window
            } else {
                uncut.clone()
            };
            (
                percentile(&widths(&window), STEADY_TARGET_PERCENT),
                percentile(&heights(&window), STEADY_TARGET_PERCENT),
            )
        } else {
            (global_width, global_height)
        };
        let own_width = raw.rect.right - raw.rect.left;
        let own_height = raw.rect.bottom - raw.rect.top;
        let mut width = own_width.max(target_width);
        let mut height = own_height.max(target_height);
        if !cut[index] {
            width = width.min(own_width * STEADY_GROWTH_LIMIT);
            height = height.min(own_height * STEADY_GROWTH_LIMIT);
        }
        let placed = place_at_edges(raw.rect, width, height, pages[index]);
        faces.push(SteadyFace { raw, rect: placed });
    }

    // Smooth the page-space centre across stretches of at least three
    // detections joined by a confidently measured scroll.
    let offsets: Vec<(f64, f64)> = detections
        .iter()
        .map(|detection| motion.map_or((0.0, 0.0), |motion| motion.offset(detection.time)))
        .collect();
    let page_centres: Vec<(f64, f64)> = detections
        .iter()
        .zip(&offsets)
        .map(|(detection, offset)| {
            let (x, y) = rect_center(detection.rect);
            (x - offset.0, y - offset.1)
        })
        .collect();
    let links: Vec<bool> = (0..detections.len().saturating_sub(1))
        .map(|index| {
            motion.is_some_and(|motion| {
                motion.has_scroll(detections[index].time, detections[index + 1].time)
            })
        })
        .collect();
    let mut start = 0usize;
    while start + 2 < detections.len() {
        if !links[start] {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < links.len() && links[end] {
            end += 1;
        }
        // Detections `start..=end` share a confident scroll run.
        for index in start..=end {
            let low = index.saturating_sub(STEADY_SMOOTH_NEIGHBOURS).max(start);
            let high = (index + STEADY_SMOOTH_NEIGHBOURS).min(end);
            let median_x = percentile(
                &page_centres[low..=high]
                    .iter()
                    .map(|centre| centre.0)
                    .collect::<Vec<_>>(),
                0.5,
            );
            let median_y = percentile(
                &page_centres[low..=high]
                    .iter()
                    .map(|centre| centre.1)
                    .collect::<Vec<_>>(),
                0.5,
            );
            let face = &mut faces[index];
            let width = face.rect.right - face.rect.left;
            let height = face.rect.bottom - face.rect.top;
            let offset = offsets[index];
            let placed = place_with_size((median_x + offset.0, median_y + offset.1), width, height);
            face.rect = shift_to_contain(placed, face.raw.rect);
        }
        // `end` is past `start`, so every pass moves forward.
        start = end;
    }
    faces
}

/// Place a `width` by `height` box at `centre`, keeping it inside the frame
/// only through the normal clamp at span-push time.
fn place_with_size(centre: (f64, f64), width: f64, height: f64) -> RedactionRect {
    RedactionRect {
        left: centre.0 - width / 2.0,
        top: centre.1 - height / 2.0,
        right: centre.0 + width / 2.0,
        bottom: centre.1 + height / 2.0,
    }
}

/// Place a grown box around `raw`. On a page edge the edge inside the page
/// stays fixed and the hidden side grows through the page edge, which the page
/// clip trims; elsewhere the box stays centred on the detection.
fn place_at_edges(
    raw: RedactionRect,
    width: f64,
    height: f64,
    page: Option<RedactionRect>,
) -> RedactionRect {
    let (centre_x, centre_y) = rect_center(raw);
    let mut left = centre_x - width / 2.0;
    let mut right = centre_x + width / 2.0;
    let mut top = centre_y - height / 2.0;
    let mut bottom = centre_y + height / 2.0;
    if let Some(page) = page {
        let tolerance_x = (page.right - page.left) * STEADY_EDGE_TOLERANCE;
        let tolerance_y = (page.bottom - page.top) * STEADY_EDGE_TOLERANCE;
        let touches_left = raw.left <= page.left + tolerance_x;
        let touches_right = raw.right >= page.right - tolerance_x;
        let touches_top = raw.top <= page.top + tolerance_y;
        let touches_bottom = raw.bottom >= page.bottom - tolerance_y;
        let (own_left, own_right) = (raw.left, raw.right);
        let (own_top, own_bottom) = (raw.top, raw.bottom);
        if touches_left && touches_right {
            left = own_left;
            right = own_right;
        } else if touches_left {
            // The face continues to the left of the page: keep the visible
            // right edge and grow through the edge.
            right = own_right;
            left = right - width;
        } else if touches_right {
            left = own_left;
            right = left + width;
        }
        if touches_top && touches_bottom {
            top = own_top;
            bottom = own_bottom;
        } else if touches_top {
            bottom = own_bottom;
            top = bottom - height;
        } else if touches_bottom {
            top = own_top;
            bottom = top + height;
        }
    }
    RedactionRect {
        left,
        top,
        right,
        bottom,
    }
}

/// Shift `placed` by the smallest amount that makes it contain `raw`. The
/// placed box is at least as large as the detection, so each axis needs a
/// shift in one direction at most.
fn shift_to_contain(placed: RedactionRect, raw: RedactionRect) -> RedactionRect {
    let dx = if placed.left > raw.left + 1e-9 {
        raw.left - placed.left
    } else if placed.right < raw.right - 1e-9 {
        raw.right - placed.right
    } else {
        0.0
    };
    let dy = if placed.top > raw.top + 1e-9 {
        raw.top - placed.top
    } else if placed.bottom < raw.bottom - 1e-9 {
        raw.bottom - placed.bottom
    } else {
        0.0
    };
    motion::shift_rect(placed, dx, dy)
}

fn detection_touches_page_edge(rect: RedactionRect, page: RedactionRect) -> bool {
    let tolerance_x = (page.right - page.left) * STEADY_EDGE_TOLERANCE;
    let tolerance_y = (page.bottom - page.top) * STEADY_EDGE_TOLERANCE;
    rect.left <= page.left + tolerance_x
        || rect.right >= page.right - tolerance_x
        || rect.top <= page.top + tolerance_y
        || rect.bottom >= page.bottom - tolerance_y
}

/// The 10 fps still sampling slot for a source time. Flooring (rather than
/// rounding) keeps samples on whole 0.1 s boundaries, so a still track never
/// skips a slot when it resumes and every native frame has a nearby sample.
fn still_slot(time: f64) -> i64 {
    (time / STEP + 1e-6).floor() as i64
}

/// The page to clip a face to, or `None` when the face is not on the page.
///
/// The page is one steady rect for the whole stretch between cuts, so a pause
/// next to a scroll uses it too. A face belongs to the page when its detection
/// centre lies inside it; fixed UI and other windows stay unclipped. `None`
/// also when the stretch showed no reliable page, and then masks must be left
/// alone.
fn page_if_inside(
    motion: Option<&ScrollMotion>,
    detection: RedactionRect,
    time: f64,
) -> Option<RedactionRect> {
    let page = motion?.page_at(time)?;
    let (x, y) = rect_center(detection);
    (x >= page.left && x <= page.right && y >= page.top && y <= page.bottom).then_some(page)
}

#[cfg(test)]
fn centre_in_page(rect: RedactionRect, page: RedactionRect) -> bool {
    let (x, y) = rect_center(rect);
    x >= page.left && x <= page.right && y >= page.top && y <= page.bottom
}

/// Expand `rect` by `shift` on all four sides, so a face blurred between two
/// samples stays inside the mask.
fn dilated(rect: RedactionRect, shift: (f64, f64)) -> RedactionRect {
    if shift.0 <= 0.0 && shift.1 <= 0.0 {
        return rect;
    }
    RedactionRect::from_corners(
        (rect.left - shift.0, rect.top - shift.1),
        (rect.right + shift.0, rect.bottom + shift.1),
    )
    .unwrap_or(rect)
}

/// Align every span to whole source frames. `sendcmd` compares a command time
/// with frame timestamps, so a span that switches inside a frame can land on
/// the wrong side of it; spans are floored to frame boundaries so that cannot
/// happen. Spans that are not adjacent keep their gap: a span dropped because
/// none of its rect lands on scrolling content must stay uncovered, or it
/// would be drawn over the fixed UI it was dropped for.
///
/// This does not add end frames; both passes emit those themselves at their
/// own times, so no frame ever carries a neighbour's stale rect while the page
/// scrolls.
pub(super) fn frame_align_spans_exact(
    spans: &mut Vec<RedactionSpan>,
    duration: f64,
    frame_step: f64,
) {
    if spans.is_empty() || !(frame_step > 0.0) || !frame_step.is_finite() {
        return;
    }
    let frame_floor = |time: f64| (time / frame_step + 1e-9).floor() * frame_step;
    let frame_ceil = |time: f64| (time / frame_step - 1e-9).ceil() * frame_step;

    let mut aligned: Vec<RedactionSpan> = Vec::with_capacity(spans.len());
    let mut previous_end: Option<f64> = None;
    for span in spans.drain(..) {
        if previous_end.is_some_and(|end| end >= duration) {
            break;
        }
        let start = frame_floor(span.start);
        // A span after a gap starts on its own frame; adjacent spans continue
        // at the previous end.
        let start = match previous_end {
            Some(end) => start.max(end),
            None => start,
        };
        if start >= duration {
            break;
        }
        let end = frame_ceil(span.end).max(start + frame_step).min(duration);
        if end <= start {
            continue;
        }
        aligned.push(RedactionSpan {
            start,
            end,
            rect: span.rect,
        });
        previous_end = Some(end);
    }
    *spans = aligned;
}

fn percentile(values: &[f64], percent: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() - 1) as f64 * percent.clamp(0.0, 1.0)).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

/// Sub-spans between two detections with a confidently measured scroll: hold
/// the steady size and ride the measured page offset. The page-space centre is
/// interpolated between the two detections, exactly as the propagation did, so
/// the box keeps one size and moves with the page instead of unioning two
/// predictions.
fn steady_subspans(
    spans: &mut Vec<RedactionSpan>,
    a: &SteadyFace,
    b: &SteadyFace,
    motion: &ScrollMotion,
    duration: f64,
    frame_step: f64,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let gap = b.raw.time - a.raw.time;
    if gap <= 1e-9 {
        return Ok(());
    }
    // One sub-span per source frame: a sub-frame step makes frame snapping
    // round a half-frame boundary up, drifting the later spans off the frames
    // their detections belong to.
    let steps = ((gap / frame_step.max(1e-6)).round() as usize).max(1);
    let (offset_ax, offset_ay) = motion.offset(a.raw.time);
    let (offset_bx, offset_by) = motion.offset(b.raw.time);
    let (centre_ax, centre_ay) = rect_center(a.rect);
    let (centre_bx, centre_by) = rect_center(b.rect);
    let page_ax = centre_ax - offset_ax;
    let page_ay = centre_ay - offset_ay;
    let page_bx = centre_bx - offset_bx;
    let page_by = centre_by - offset_by;
    let width_a = a.rect.right - a.rect.left;
    let height_a = a.rect.bottom - a.rect.top;
    let width_b = b.rect.right - b.rect.left;
    let height_b = b.rect.bottom - b.rect.top;
    let page_a = page_if_inside(Some(motion), a.raw.rect, a.raw.time);
    let page_b = page_if_inside(Some(motion), b.raw.rect, b.raw.time);
    for step in 0..steps {
        let from = step as f64 / steps as f64;
        let to = (step + 1) as f64 / steps as f64;
        let start_time = a.raw.time + gap * from;
        let end_time = a.raw.time + gap * to;
        let detection_frame = step == 0;
        let rect = if detection_frame {
            a.rect
        } else {
            let (offset_x, offset_y) = motion.offset(start_time);
            let centre = (
                offset_x + page_ax + (page_bx - page_ax) * from,
                offset_y + page_ay + (page_by - page_ay) * from,
            );
            let width = width_a + (width_b - width_a) * from;
            let height = height_a + (height_b - height_a) * from;
            place_with_size(centre, width, height)
        };
        let page = if detection_frame {
            page_a
        } else if page_a.is_some() && page_b.is_some() {
            page_a
        } else {
            None
        };
        push_subspan(
            spans, start_time, end_time, rect, page, duration, span_count,
        )?;
    }
    Ok(())
}

/// Sub-spans between two detections with no confidently measured scroll
/// between them. A one-frame gap uses each detection's own rect for its own
/// frame, with no union and no dilation: the spans sit on the native frame
/// grid, so there is nothing to cover between them. A multi-frame gap
/// covers both detections while they are less than a box apart, and otherwise
/// interpolates the position, plus a small dilation for the face's own
/// movement (sampling is sparse only while the page is still).
fn gap_subspans(
    spans: &mut Vec<RedactionSpan>,
    a: &SteadyFace,
    b: &SteadyFace,
    motion: Option<&ScrollMotion>,
    duration: f64,
    frame_step: f64,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let gap = b.raw.time - a.raw.time;
    if gap <= 1e-9 {
        return Ok(());
    }
    let steps = ((gap / frame_step.max(1e-6)).round() as usize).max(1);
    let (centre_ax, centre_ay) = rect_center(a.rect);
    let (centre_bx, centre_by) = rect_center(b.rect);
    let width = (a.rect.right - a.rect.left).max(b.rect.right - b.rect.left);
    let height = (a.rect.bottom - a.rect.top).max(b.rect.bottom - b.rect.top);
    let dilation = face_page_frame_shift(a, b, motion, frame_step);
    let page_a = page_if_inside(motion, a.raw.rect, a.raw.time);
    let page_b = page_if_inside(motion, b.raw.rect, b.raw.time);
    for step in 0..steps {
        let from = step as f64 / steps as f64;
        let to = (step + 1) as f64 / steps as f64;
        let start_time = a.raw.time + gap * from;
        let end_time = a.raw.time + gap * to;
        let detection_frame = step == 0;
        let rect = if detection_frame {
            a.rect
        } else {
            let centre = (
                centre_ax + (centre_bx - centre_ax) * from,
                centre_ay + (centre_by - centre_ay) * from,
            );
            let rect = RedactionRect {
                left: centre.0 - width / 2.0,
                top: centre.1 - height / 2.0,
                right: centre.0 + width / 2.0,
                bottom: centre.1 + height / 2.0,
            };
            // No measured scroll says when the face moved inside this gap, so
            // cover both ends: a page that starts to creep holds still first
            // and then jumps, which an even interpolation runs ahead of. On a
            // still page the two ends coincide and nothing grows. A longer
            // jump keeps the interpolated place: covering both ends of that
            // would stretch the box into a column.
            let rect = dilated(rect, dilation);
            if (centre_bx - centre_ax).abs() < width && (centre_by - centre_ay).abs() < height {
                super::motion::bounding_union(rect, super::motion::bounding_union(a.rect, b.rect))
            } else {
                rect
            }
        };
        let page = if detection_frame {
            page_a
        } else if page_a.is_some() && page_b.is_some() {
            page_a
        } else {
            None
        };
        push_subspan(
            spans, start_time, end_time, rect, page, duration, span_count,
        )?;
    }
    Ok(())
}

/// The face's own page-space motion between two detections, per native frame,
/// capped so the dilation for sparse samples cannot stretch a box. The page
/// shift the face rides is removed, so a fast scroll contributes nothing.
fn face_page_frame_shift(
    a: &SteadyFace,
    b: &SteadyFace,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
) -> (f64, f64) {
    let frames = ((b.raw.time - a.raw.time) / frame_step.max(1e-6)).max(1.0);
    let (a_x, a_y) = rect_center(a.rect);
    let (b_x, b_y) = rect_center(b.rect);
    let (page_ax, page_ay) = match motion {
        Some(motion) => {
            let (offset_x, offset_y) = motion.offset(a.raw.time);
            (a_x - offset_x, a_y - offset_y)
        }
        None => (a_x, a_y),
    };
    let (page_bx, page_by) = match motion {
        Some(motion) => {
            let (offset_x, offset_y) = motion.offset(b.raw.time);
            (b_x - offset_x, b_y - offset_y)
        }
        None => (b_x, b_y),
    };
    let sides = (a.rect.right - a.rect.left)
        .max(a.rect.bottom - a.rect.top)
        .max(b.rect.right - b.rect.left)
        .max(b.rect.bottom - b.rect.top)
        .max(1e-9);
    let limit = FACE_MOVE_DILATION_SIDES * sides;
    (
        ((page_bx - page_ax) / frames).abs().min(limit),
        ((page_by - page_ay) / frames).abs().min(limit),
    )
}

/// Lead or tail frames for a track the measured scroll cannot extend. One rect
/// per native frame moves along the detection's velocity when the per-frame
/// move is plausible, and stays at the detection's position otherwise. The
/// rectangle is never unioned across the window, so a wrong velocity can only
/// misplace a frame, never stretch one into a column. While sampling is dense
/// (the page is moving) the window is one or two frames.
fn fallback_extension(
    rect: RedactionRect,
    time: f64,
    duration: f64,
    frame_step: f64,
    motion: Option<&ScrollMotion>,
    forward: bool,
    velocity: (f64, f64),
) -> Vec<(f64, f64, RedactionRect)> {
    let frames = if motion
        .is_some_and(|motion| motion.is_moving(time, MOVING_RANGE_PAD_FRAMES * frame_step))
    {
        2
    } else {
        (STEP / frame_step.max(1e-6)).round().max(1.0) as usize
    };
    let velocity = if fallback_velocity_is_plausible(velocity, rect, frame_step) {
        velocity
    } else {
        (0.0, 0.0)
    };
    let detection_frame = (time / frame_step.max(1e-6)).round() as i64;
    let mut spans = Vec::with_capacity(frames);
    if forward {
        for frame in detection_frame..detection_frame + frames as i64 {
            let start = frame as f64 * frame_step;
            if start >= duration - 1e-9 {
                break;
            }
            let end = (start + frame_step).min(duration);
            let elapsed = start - time;
            let rect = motion::shift_rect(rect, velocity.0 * elapsed, velocity.1 * elapsed);
            spans.push((start, end, rect));
        }
    } else {
        for frame in (detection_frame - frames as i64).max(0)..detection_frame {
            let start = frame as f64 * frame_step;
            let end = (start + frame_step).min(time);
            if end <= start {
                continue;
            }
            let elapsed = start - time;
            let rect = motion::shift_rect(rect, velocity.0 * elapsed, velocity.1 * elapsed);
            spans.push((start, end, rect));
        }
    }
    spans
}

/// Whether a fallback's per-frame move is small enough to be a real face path
/// rather than a mislinked track; an implausible velocity keeps the rect still.
fn fallback_velocity_is_plausible(
    velocity: (f64, f64),
    rect: RedactionRect,
    frame_step: f64,
) -> bool {
    let sides = (rect.right - rect.left)
        .max(rect.bottom - rect.top)
        .max(1e-9);
    velocity.0.abs().max(velocity.1.abs()) * frame_step <= FALLBACK_MAX_FRAME_SIDES * sides
}

/// Snap the face spans to the frame grid, then add a margin of whole frames
/// at each end, each frame at its own position along the measured scroll.
/// Copying a neighbour's rect into that margin would draw a stale box while
/// the page scrolls, and could place it over a spot the face has not reached.
///
/// The margin covers [`EDGE_MARGIN_SECONDS`]: a face that fades in with a
/// loading thumbnail, or starts to move with a scroll, is already on screen a
/// frame or two before the detector first finds it, and is still on screen a
/// frame or two after it last does.
fn align_face_spans(
    spans: &mut Vec<RedactionSpan>,
    duration: f64,
    frame_step: f64,
    motion: Option<&ScrollMotion>,
) {
    frame_align_spans_exact(spans, duration, frame_step);
    let margin_frames = edge_margin_frames(frame_step);
    for margin in 0..margin_frames {
        let Some(first) = spans.first().copied() else {
            return;
        };
        if first.start <= 1e-9 {
            break;
        }
        let start = (first.start - frame_step).max(0.0);
        if start >= first.start {
            break;
        }
        let rect = placed_at(first.rect, first.start, start, motion);
        let at = (start + first.start) * 0.5;
        if margin > 0 && !margin_in_view(motion, rect, at) {
            break;
        }
        let page = page_if_inside(motion, rect, at);
        let Some(rect) = clipped(rect, page) else {
            break;
        };
        spans.insert(
            0,
            RedactionSpan {
                start,
                end: first.start,
                rect,
            },
        );
    }
    for margin in 0..margin_frames {
        let Some(last) = spans.last().copied() else {
            return;
        };
        if last.end >= duration - 1e-9 {
            break;
        }
        let end = (last.end + frame_step).min(duration);
        if end <= last.end {
            break;
        }
        let rect = placed_at(last.rect, last.start, last.end, motion);
        let at = (last.end + end) * 0.5;
        if margin > 0 && !margin_in_view(motion, rect, at) {
            break;
        }
        let page = page_if_inside(motion, rect, at);
        let Some(rect) = clipped(rect, page) else {
            break;
        };
        spans.push(RedactionSpan {
            start: last.end,
            end,
            rect,
        });
    }
}

/// Whether a margin frame's box is still where the face can be seen: its
/// centre inside the page, or the scrolling viewport when no page is known.
/// The first margin frame is always drawn; the rest stop once the scroll has
/// carried the box out of view, so a face that left the page is not chased.
fn margin_in_view(motion: Option<&ScrollMotion>, rect: RedactionRect, time: f64) -> bool {
    let Some(motion) = motion else {
        return true;
    };
    let Some(view) = motion.page_at(time).or_else(|| motion.viewport_at(time)) else {
        return true;
    };
    let (x, y) = rect_center(rect);
    x >= view.left && x <= view.right && y >= view.top && y <= view.bottom
}

/// Whole frames in the edge margin: at least one, and enough to span
/// [`EDGE_MARGIN_SECONDS`] at the source frame rate.
fn edge_margin_frames(frame_step: f64) -> usize {
    if !(frame_step > 0.0) {
        return 1;
    }
    ((EDGE_MARGIN_SECONDS / frame_step) - 1e-6).ceil().max(1.0) as usize
}

/// The same box moved from `from` to `to` along the measured scroll. Without a
/// confident displacement the box stays where it was.
fn placed_at(
    rect: RedactionRect,
    from: f64,
    to: f64,
    motion: Option<&ScrollMotion>,
) -> RedactionRect {
    match motion.and_then(|motion| motion.displacement(from, to)) {
        Some((dx, dy)) => motion::shift_rect(rect, dx, dy),
        None => rect,
    }
}

/// Pad a rect, trim it to the scrolling content, then to the frame. Padding
/// comes before the viewport clip so the clip is the last word: a box may not
/// reach past the page even by its padding. `None` when nothing of it remains.
fn padded_clipped(rect: RedactionRect, viewport: Option<RedactionRect>) -> Option<RedactionRect> {
    clipped(padded(rect), viewport)
}

/// Trim an already padded rect to the scrolling content, then to the frame.
fn clipped(rect: RedactionRect, viewport: Option<RedactionRect>) -> Option<RedactionRect> {
    let rect = match viewport {
        Some(viewport) => motion::overlap(rect, viewport)?,
        None => rect,
    };
    clamped_to_frame(rect)
}

fn push_subspan(
    spans: &mut Vec<RedactionSpan>,
    start: f64,
    end: f64,
    rect: RedactionRect,
    viewport: Option<RedactionRect>,
    duration: f64,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let mut start = start.clamp(0.0, duration);
    let end = end.clamp(0.0, duration);
    if end <= start {
        return Ok(());
    }
    if let Some(previous) = spans.last() {
        if start < previous.end {
            start = previous.end;
        }
    }
    if end <= start {
        return Ok(());
    }
    // Padding first, then the viewport clip, then the frame: the box may not
    // reach past the scrolling content even by its padding, and a rect that
    // leaves the unit square would fail mask validation and abort the export.
    let Some(rect) = padded_clipped(rect, viewport) else {
        return Ok(());
    };
    if let Some(previous) = spans.last_mut() {
        if previous.rect == rect && (start - previous.end).abs() <= 1e-9 {
            previous.end = end;
            return Ok(());
        }
    }
    anyhow::ensure!(
        *span_count < MAX_SPANS,
        "face detection produced more than {MAX_SPANS} redaction spans"
    );
    spans.push(RedactionSpan { start, end, rect });
    *span_count += 1;
    Ok(())
}

fn padded(rect: RedactionRect) -> RedactionRect {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    RedactionRect::from_corners(
        (rect.left - width * PADDING, rect.top - height * PADDING),
        (rect.right + width * PADDING, rect.bottom + height * PADDING),
    )
    .unwrap_or(rect)
}

/// Trim a rect to the frame's unit square, or `None` when no part of it is on
/// screen.
fn clamped_to_frame(rect: RedactionRect) -> Option<RedactionRect> {
    let left = rect.left.max(0.0);
    let top = rect.top.max(0.0);
    let right = rect.right.min(1.0);
    let bottom = rect.bottom.min(1.0);
    (left < right && top < bottom).then_some(RedactionRect {
        left,
        top,
        right,
        bottom,
    })
}

/// Unpadded area a span built around `detection` may reach: twice the area of
/// the padded detection, converted back from the padding applied to every
/// stored span.
fn span_area_cap(detection: RedactionRect) -> f64 {
    2.0 * rect_area(padded(detection)) / PADDED_AREA_FACTOR
}

/// Shrink `rect` around its centre until its area is at most `max_area`,
/// keeping its aspect ratio, so a stray propagation cannot balloon a mask.
fn capped_area(rect: RedactionRect, max_area: f64) -> RedactionRect {
    let area = rect_area(rect);
    if area <= max_area + 1e-12 || max_area <= 0.0 || !area.is_finite() {
        return rect;
    }
    let scale = (max_area / area).sqrt();
    let (centre_x, centre_y) = rect_center(rect);
    let half_width = (rect.right - rect.left) * scale / 2.0;
    let half_height = (rect.bottom - rect.top) * scale / 2.0;
    RedactionRect::from_corners(
        (centre_x - half_width, centre_y - half_height),
        (centre_x + half_width, centre_y + half_height),
    )
    .unwrap_or(rect)
}

#[cfg(test)]
fn bounding_union(a: RedactionRect, b: RedactionRect) -> RedactionRect {
    RedactionRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn rect_area(rect: RedactionRect) -> f64 {
    (rect.right - rect.left).max(0.0) * (rect.bottom - rect.top).max(0.0)
}

fn intersection_area(a: RedactionRect, b: RedactionRect) -> f64 {
    let width = (a.right.min(b.right) - a.left.max(b.left)).max(0.0);
    let height = (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0.0);
    width * height
}

fn iou(a: RedactionRect, b: RedactionRect) -> f64 {
    let overlap = intersection_area(a, b);
    if overlap <= 0.0 {
        return 0.0;
    }
    overlap / (rect_area(a) + rect_area(b) - overlap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn decode_grid_preserves_motion_and_the_first_still_sample() {
        let grid = DecodeGrid::new(1.0, 60.0, 6.0, |n| (8..=13).contains(&n));
        assert_eq!(
            grid.indices().take(11).collect::<Vec<_>>(),
            [0, 6, 8, 9, 10, 11, 12, 13, 14, 18, 24]
        );
        let fractional = DecodeGrid::new(1.0, 29.97, 2.997, |_| false);
        assert!(fractional.filter().is_empty());
    }

    /// The validation clip, provided by `APEXSHOT_REDACT_CLIP`. The ignored
    /// validators return early when it is unset.
    fn validation_clip() -> Option<PathBuf> {
        match std::env::var_os("APEXSHOT_REDACT_CLIP") {
            Some(path) => Some(PathBuf::from(path)),
            None => {
                eprintln!("[measure] set APEXSHOT_REDACT_CLIP to the validation clip");
                None
            }
        }
    }

    /// Per-run output for the ignored validators' reports:
    /// `apexshot-redact/` under the system temp directory.
    fn scratch_dir() -> PathBuf {
        let directory = std::env::temp_dir().join("apexshot-redact");
        std::fs::create_dir_all(&directory).expect("create the redaction scratch directory");
        directory
    }

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> RedactionRect {
        RedactionRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn detection(time: f64, rect: RedactionRect, score: f32) -> Detection {
        Detection { time, rect, score }
    }

    fn track(detections: Vec<Detection>) -> Track {
        Track { detections }
    }

    fn covers(outer: RedactionRect, inner: RedactionRect) -> bool {
        outer.left <= inner.left + 1e-9
            && outer.top <= inner.top + 1e-9
            && outer.right + 1e-9 >= inner.right
            && outer.bottom + 1e-9 >= inner.bottom
    }

    #[test]
    fn a_face_span_riding_past_an_edge_is_trimmed_to_the_frame() {
        let mut span_count = 0;
        let mut spans = Vec::new();
        push_subspan(
            &mut spans,
            0.0,
            1.0,
            rect(-0.2, -0.1, 0.4, 1.1),
            None,
            2.0,
            &mut span_count,
        )
        .unwrap();
        assert_eq!(spans.len(), 1);
        let trimmed = spans[0].rect;
        assert!(trimmed.left >= 0.0 && trimmed.top >= 0.0, "{trimmed:?}");
        assert!(trimmed.right <= 1.0 && trimmed.bottom <= 1.0, "{trimmed:?}");
        assert!(covers(trimmed, rect(0.0, 0.0, 0.4, 1.0)), "{trimmed:?}");

        // Entirely off screen: `padded` falls back to the raw rect here, and
        // the clamp still drops the span instead of storing an invalid one.
        push_subspan(
            &mut spans,
            1.0,
            2.0,
            rect(0.2, -0.5, 0.6, -0.1),
            None,
            2.0,
            &mut span_count,
        )
        .unwrap();
        assert_eq!(spans.len(), 1);
    }

    /// Build the three stride tensors for a test: one cell at (`row`,
    /// `column`) with the given class/objectness scores and box offsets.
    fn yunet_tensors(
        rows: usize,
        columns: usize,
        cells: &[(usize, usize, f32, f32, [f32; 4])],
    ) -> (NdTensor<f32, 3>, NdTensor<f32, 3>, NdTensor<f32, 3>) {
        let n = rows * columns;
        let mut cls = NdTensor::<f32, 3>::zeros([1, n, 1]);
        let mut obj = NdTensor::<f32, 3>::zeros([1, n, 1]);
        let mut bbox = NdTensor::<f32, 3>::zeros([1, n, 4]);
        for &(row, column, class, objectness, box_offsets) in cells {
            let cell = row * columns + column;
            cls.data_mut().unwrap()[cell] = class;
            obj.data_mut().unwrap()[cell] = objectness;
            let data = bbox.data_mut().unwrap();
            data[cell * 4..cell * 4 + 4].copy_from_slice(&box_offsets);
        }
        (cls, obj, bbox)
    }

    #[test]
    fn yunet_decode_reads_a_synthetic_cell() {
        let (rows, columns) = (4usize, 5usize);
        // Cell (2, 3): score sqrt(0.9 * 0.9) = 0.9, centre (3.5, 2.5) * 8,
        // box 0.1 x 0.2 cells (0.8 x 1.6 model pixels).
        let (cls, obj, bbox) = yunet_tensors(
            rows,
            columns,
            &[(2, 3, 0.9, 0.9, [0.5, 0.5, 0.1f32.ln(), 0.2f32.ln()])],
        );
        let mut candidates = Vec::new();
        collect_yunet_candidates(&cls, &obj, &bbox, 8, rows, columns, 40, 32, &mut candidates)
            .unwrap();
        assert_eq!(candidates.len(), 1);
        let detection = candidates[0];
        assert!((f64::from(detection.score) - 0.9).abs() < 1e-6);
        assert!((detection.rect.left - 27.6 / 40.0).abs() < 1e-6);
        assert!((detection.rect.right - 28.4 / 40.0).abs() < 1e-6);
        assert!((detection.rect.top - 19.2 / 32.0).abs() < 1e-6);
        assert!((detection.rect.bottom - 20.8 / 32.0).abs() < 1e-6);
    }

    #[test]
    fn yunet_decode_drops_low_scores_and_padding() {
        let (rows, columns) = (92usize, 160usize);
        let mut candidates = Vec::new();
        // A weak cell and a strong cell fully inside the bottom padding.
        let (cls, obj, bbox) = yunet_tensors(
            rows,
            columns,
            &[
                (10, 10, 0.3, 0.3, [0.5, 0.5, 0.0, 0.0]),
                // 736 / 8 = 92 rows; row 91 centres at 732 model pixels, past
                // the 720-pixel frame.
                (91, 10, 0.9, 0.9, [0.5, 0.5, 0.0f32.ln(), 0.0f32.ln()]),
            ],
        );
        collect_yunet_candidates(
            &cls,
            &obj,
            &bbox,
            8,
            rows,
            columns,
            1280,
            720,
            &mut candidates,
        )
        .unwrap();
        assert!(candidates.is_empty());
    }

    #[test]
    fn yunet_tensor_shapes_are_checked() {
        let cls = NdTensor::<f32, 3>::zeros([1, 3, 1]);
        let obj = NdTensor::<f32, 3>::zeros([1, 3, 1]);
        let bbox = NdTensor::<f32, 3>::zeros([1, 3, 4]);
        let mut candidates = Vec::new();
        let error = collect_yunet_candidates(&cls, &obj, &bbox, 8, 2, 2, 32, 32, &mut candidates)
            .unwrap_err();
        assert!(error.to_string().contains("class shape"));
        let cls = NdTensor::<f32, 3>::zeros([1, 4, 1]);
        let obj = NdTensor::<f32, 3>::zeros([1, 4, 1]);
        let bbox = NdTensor::<f32, 3>::zeros([1, 4, 4]);
        collect_yunet_candidates(&cls, &obj, &bbox, 8, 2, 2, 32, 32, &mut candidates).unwrap();
        assert!(candidates.is_empty());
    }

    #[test]
    fn decoded_frame_keeps_the_aspect_and_caps_the_long_side() {
        assert_eq!(face_frame_dimensions(1920, 1200), (1280, 800));
        assert_eq!(face_frame_dimensions(1920, 1080), (1280, 720));
        assert_eq!(face_frame_dimensions(1080, 1920), (720, 1280));
        assert_eq!(face_frame_dimensions(1280, 800), (1280, 800));
        // Both dimensions stay even for the decoder's chroma planes.
        let (width, height) = face_frame_dimensions(1366, 768);
        assert_eq!(width % 2, 0);
        assert_eq!(height % 2, 0);
    }

    #[test]
    fn input_dimensions_pad_to_multiples_of_32() {
        assert_eq!(pad_to_multiple(1280), 1280);
        assert_eq!(pad_to_multiple(800), 800);
        assert_eq!(pad_to_multiple(720), 736);
        assert_eq!(pad_to_multiple(801), 832);
        assert_eq!(model_input_dimensions(1280, 720), (1280, 736));
        assert_eq!(model_input_dimensions(1280, 800), (1280, 800));
    }

    #[test]
    fn prediction_links_a_face_moving_one_and_a_half_its_size() {
        let side = 0.2;
        let first = rect(0.10, 0.40, 0.10 + side, 0.40 + side);
        let second = rect(
            first.left + 1.5 * side,
            first.top,
            first.right + 1.5 * side,
            first.bottom,
        );
        let face_track = track(vec![
            detection(0.0, first, 0.9),
            detection(0.1, second, 0.9),
        ]);
        let predicted = face_track.predict(0.2);
        let third = rect(
            second.left + 1.5 * side,
            second.top,
            second.right + 1.5 * side,
            second.bottom,
        );
        assert!(
            iou(predicted, third) > 0.9,
            "prediction {predicted:?} vs {third:?}"
        );
        assert!(match_quality(predicted, third).is_some());
    }

    #[test]
    fn sub_spans_cover_both_endpoints_in_order() {
        let first = detection(0.0, rect(0.10, 0.40, 0.30, 0.60), 0.9);
        let second = detection(0.2, rect(0.50, 0.40, 0.70, 0.60), 0.9);
        let face_track = track(vec![first, second]);
        let mut span_count = 0;
        let spans = track_spans(&face_track, 1.0, None, 1.0 / 30.0, &mut span_count).unwrap();
        assert!(!spans.is_empty());
        for span in &spans {
            assert!(span.start < span.end);
            assert!(span.start >= 0.0 && span.end <= 1.0);
            assert!(span.rect.left < span.rect.right);
            assert!(span.rect.top < span.rect.bottom);
        }
        for pair in spans.windows(2) {
            assert!(pair[0].end <= pair[1].start + 1e-9);
        }
        let at = |time: f64| {
            spans
                .iter()
                .find(|span| span.start <= time && time < span.end)
                .expect("a span at each endpoint")
        };
        assert!(covers(at(0.0).rect, padded(first.rect)));
        assert!(covers(at(0.2).rect, padded(second.rect)));
    }

    #[test]
    fn text_boxes_come_from_the_nearest_sample_only() {
        let gate = ScanGate::new();
        let early = [ScanHit {
            time: 1.0,
            kind: RedactionKind::Text,
            rect: rect(0.10, 0.30, 0.30, 0.35),
        }];
        let late = [ScanHit {
            time: 1.1,
            kind: RedactionKind::Text,
            rect: rect(0.10, 0.50, 0.30, 0.55),
        }];
        gate.text_sampled(1.0, &early, 1);
        gate.text_sampled(1.1, &late, 2);
        // Two samples inside the attach window, but only the nearer one is
        // drawn: the stale box at the other scroll position never appears.
        let near = gate.text_hits_near(1.06, None);
        assert_eq!(near.len(), 1, "one sample's boxes, not both");
        assert!((near[0].time - 1.1).abs() < 1e-9);
        assert_eq!(near[0].rect, late[0].rect);
        let near = gate.text_hits_near(1.04, None);
        assert_eq!(near.len(), 1);
        assert!((near[0].time - 1.0).abs() < 1e-9);
        assert_eq!(near[0].rect, early[0].rect);

        // The drawn box follows the measured scroll from the sample to the
        // frame, so it sits over the value instead of where it was found.
        let steps: Vec<_> = std::iter::once(motion::MotionStep::default())
            .chain(std::iter::repeat(motion::MotionStep {
                shift: (0.0, -0.01),
                region: None,
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            }))
            .take(120)
            .collect();
        let motion = ScrollMotion::from_steps(1.0 / 60.0, steps);
        let moved = gate.text_hits_near(1.06, Some(&motion));
        assert_eq!(moved.len(), 1);
        assert!(
            moved[0].rect.top > late[0].rect.top,
            "the box rides back down the page: {:?} vs {:?}",
            moved[0].rect,
            late[0].rect
        );
    }

    #[test]
    fn every_detection_is_kept_so_no_single_frame_leaks() {
        // A weak single-frame face, a strong single-frame face and a linked
        // pair all produce masks: coverage outranks dropping noisy detections.
        let weak = track(vec![detection(0.0, rect(0.1, 0.1, 0.2, 0.2), 0.60)]);
        assert!(track_confirmed(&weak));
        let strong = track(vec![detection(0.0, rect(0.1, 0.1, 0.2, 0.2), 0.80)]);
        assert!(track_confirmed(&strong));
        let pair = track(vec![
            detection(0.0, rect(0.1, 0.1, 0.2, 0.2), 0.65),
            detection(0.1, rect(0.1, 0.1, 0.2, 0.2), 0.65),
        ]);
        assert!(track_confirmed(&pair));
    }

    #[test]
    fn low_scores_extend_a_confirmed_face_but_never_start_one() {
        let face = rect(0.1, 0.1, 0.2, 0.2);
        let low_only = track(vec![detection(0.0, face, 0.45), detection(0.1, face, 0.50)]);
        assert!(!track_confirmed(&low_only));
        let mut tracks = vec![track(vec![detection(0.0, face, 0.90)])];
        // A dark profile that drops below the confirmation score keeps its
        // track instead of leaving the face bare until a confident frame.
        update_tracks(
            &mut tracks,
            vec![ScoredRect {
                rect: face,
                score: 0.45,
            }],
            0.1,
            None,
        );
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].detections.len(), 2);
        assert!(track_confirmed(&tracks[0]));
    }

    /// Measure the real face pass on the validation clip, headless. Ignored
    /// by default because it spends seconds decoding the clip. The clip comes
    /// from `APEXSHOT_REDACT_CLIP`; unset, the test prints a hint and returns.
    /// Run with:
    /// `APEXSHOT_REDACT_CLIP=<clip> cargo test --release --lib redaction -- --ignored measure_faces_only_on_clip --nocapture`
    #[test]
    #[ignore = "measures the face pass on a local clip"]
    fn measure_faces_only_on_clip() {
        let Some(clip) = validation_clip() else {
            return;
        };
        let clip = clip.as_path();
        if !clip.exists() {
            eprintln!("[measure] clip missing at {}", clip.display());
            return;
        }
        let metadata = crate::recording::editor::ffmpeg::probe_metadata(clip)
            .expect("probe the measurement clip");
        let duration = metadata.duration_seconds;
        let cancel = AtomicBool::new(false);
        // Production faces-only scanning passes the measured scroll, which is
        // what turns on the dense sampling inside moving ranges.
        let motion = super::super::motion::analyze(clip, duration).expect("analyze the scroll");
        let started = Instant::now();
        let masks = scan_faces_with_hits(
            clip,
            duration,
            &cancel,
            None,
            Some(&motion),
            None,
            None,
            |_, _, _| {},
        )
        .expect("scan the measurement clip");
        let elapsed = started.elapsed().as_secs_f64();
        let spans: usize = masks.iter().map(|mask| mask.spans.len()).sum();
        eprintln!(
            "[measure] faces-only {elapsed:.2}s for {duration:.3}s of video: {} masks, {spans} spans",
            masks.len()
        );
        assert!(
            elapsed <= 30.0,
            "faces-only scan took {elapsed:.2}s, over the 30 s target"
        );
    }

    /// Validate scroll-compensated masks on the clip without the GUI. For the
    /// 1.8–3.0 s scroll window it compares the masks against the face
    /// detections and against detections propagated forward/backward with the
    /// measured scroll. Ignored by default. The clip comes from
    /// `APEXSHOT_REDACT_CLIP`; unset, the test prints a hint and returns.
    /// `APEXSHOT_REDACT_CLIP=<clip> cargo test --release --lib scroll_mask_coverage -- --ignored --nocapture`
    #[test]
    #[ignore = "measures scroll-mask coverage on a local clip"]
    fn measure_scroll_mask_coverage_on_clip() {
        use super::super::motion;

        let Some(clip) = validation_clip() else {
            return;
        };
        let clip = clip.as_path();
        if !clip.exists() {
            eprintln!("[measure] clip missing at {}", clip.display());
            return;
        }
        let metadata = crate::recording::editor::ffmpeg::probe_metadata(clip)
            .expect("probe the measurement clip");
        let duration = metadata.duration_seconds;
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let motion = motion::analyze(clip, duration).expect("analyze the scroll");
        let mut detections: Vec<(f64, Vec<RedactionRect>)> = Vec::new();
        let masks = scan_faces_with_hits(
            clip,
            duration,
            &cancel,
            None,
            Some(&motion),
            Some(&mut detections),
            None,
            |_, _, _| {},
        )
        .expect("scan the measurement clip");
        let elapsed = started.elapsed().as_secs_f64();
        let spans: usize = masks.iter().map(|mask| mask.spans.len()).sum();
        eprintln!(
            "[measure] scroll masks: {elapsed:.2}s, {} masks, {spans} spans, {} detected frames",
            masks.len(),
            detections.len()
        );

        let masked_at = |time: f64, face: RedactionRect| {
            masks.iter().any(|mask| {
                mask.rect_at(time)
                    .is_some_and(|cover| face_coverage(cover, face) >= 0.5)
            })
        };
        let (mut detected, mut detected_masked) = (0usize, 0usize);
        let (mut expected, mut expected_masked) = (0usize, 0usize);
        let mut detection_free_frames = 0usize;
        for step in 0..=24 {
            let time = 1.8 + step as f64 * 0.05;
            let frame_detections = detections
                .iter()
                .find(|(sample, _)| (*sample - time).abs() <= 0.026)
                .map(|(_, rects)| rects.clone())
                .unwrap_or_default();
            if frame_detections.is_empty() {
                detection_free_frames += 1;
                // Faces the neighbouring detections put here after propagation.
                let mut projected: Vec<RedactionRect> = Vec::new();
                if let Some((previous_time, rects)) = detections
                    .iter()
                    .filter(|(sample, _)| *sample < time)
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                {
                    for rect in rects {
                        if let Some(moved) = motion.propagate(*rect, *previous_time, time) {
                            if !projected
                                .iter()
                                .any(|existing| face_coverage(*existing, moved) >= 0.5)
                            {
                                projected.push(moved);
                            }
                        }
                    }
                }
                if let Some((next_time, rects)) = detections
                    .iter()
                    .filter(|(sample, _)| *sample > time)
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                {
                    for rect in rects {
                        if let Some(moved) = motion.propagate(*rect, *next_time, time) {
                            if !projected
                                .iter()
                                .any(|existing| face_coverage(*existing, moved) >= 0.5)
                            {
                                projected.push(moved);
                            }
                        }
                    }
                }
                let mut masked = 0usize;
                for face in &projected {
                    expected += 1;
                    if masked_at(time, *face) {
                        masked += 1;
                        expected_masked += 1;
                    }
                }
                eprintln!(
                    "[measure] t={time:.2} detections=0 projected={} masked={masked} unmasked={}",
                    projected.len(),
                    projected.len() - masked
                );
            } else {
                let mut masked = 0usize;
                for face in &frame_detections {
                    detected += 1;
                    if masked_at(time, *face) {
                        masked += 1;
                        detected_masked += 1;
                    }
                }
                eprintln!(
                    "[measure] t={time:.2} detections={} masked={masked} unmasked={}",
                    frame_detections.len(),
                    frame_detections.len() - masked
                );
            }
        }
        eprintln!(
            "[measure] window 1.8–3.0 s: {detected_masked}/{detected} detected faces masked, \
             {expected_masked}/{expected} projected faces masked on {detection_free_frames} \
             detection-free frames"
        );
    }

    /// A measured scroll rejects a copy of the same face elsewhere on a page
    /// that repeats its thumbnails, while a detection that the measured
    /// displacement does place on the face continues the track.
    #[test]
    fn measured_scroll_match_keeps_the_face_and_rejects_a_copy() {
        use super::super::motion::MotionStep;

        let steps: Vec<MotionStep> = (0..120)
            .map(|_| MotionStep {
                shift: (0.0, -0.01),
                confidence: 1.0,
                ..MotionStep::default()
            })
            .collect();
        let scroll = ScrollMotion::from_steps(1.0 / 60.0, steps);
        let face = rect(0.10, 0.40, 0.20, 0.50);
        let mut tracks = vec![track(vec![detection(0.0, face, 0.9)])];
        // Six frames at -0.01 move the face to y 0.34; a small nudge continues
        // it, while the same face copied elsewhere must start a new track.
        let moved = rect(0.115, 0.34, 0.215, 0.44);
        update_tracks(
            &mut tracks,
            vec![ScoredRect {
                score: 0.9,
                rect: moved,
            }],
            0.1,
            Some(&scroll),
        );
        assert_eq!(tracks.len(), 1, "a nearby detection continues the track");

        let copy = rect(0.60, 0.28, 0.70, 0.38);
        update_tracks(
            &mut tracks,
            vec![ScoredRect {
                score: 0.9,
                rect: copy,
            }],
            0.2,
            Some(&scroll),
        );
        assert_eq!(
            tracks.len(),
            2,
            "the same face elsewhere starts a new track instead of moving the mask"
        );
    }

    /// A pair with a measured scroll rides the page offset at one steady size,
    /// covers both real detections, and never unions two predictions into a
    /// larger box.
    #[test]
    fn a_measured_pair_rides_at_one_size_and_covers_both_detections() {
        use super::super::motion::MotionStep;

        let steps: Vec<MotionStep> = std::iter::once(MotionStep::default())
            .chain((1..180).map(|_| MotionStep {
                shift: (0.0, -0.05),
                region: Some(rect(0.0, 0.0, 1.0, 1.0)),
                confidence: 0.9,
                moving: true,
                ..MotionStep::default()
            }))
            .collect();
        let scroll = ScrollMotion::from_steps(1.0 / 60.0, steps);
        let first = detection(0.0, rect(0.40, 0.60, 0.50, 0.70), 0.9);
        let second = detection(0.1, rect(0.40, 0.20, 0.50, 0.30), 0.9);
        let face_track = track(vec![first, second]);

        let mut span_count = 0;
        let spans =
            track_spans(&face_track, 1.0, Some(&scroll), 1.0 / 60.0, &mut span_count).unwrap();
        assert!(!spans.is_empty());
        // The two detections share one size, so every span keeps it.
        let size = (
            (first.rect.right - first.rect.left).max(second.rect.right - second.rect.left),
            (first.rect.bottom - first.rect.top).max(second.rect.bottom - second.rect.top),
        );
        for span in &spans {
            let width = span.rect.right - span.rect.left;
            let height = span.rect.bottom - span.rect.top;
            assert!(
                width <= size.0 * (1.0 + 2.0 * PADDING) + 1e-6,
                "span {:?} is wider than the pair's face",
                span.rect
            );
            assert!(
                height <= size.1 * (1.0 + 2.0 * PADDING) + 1e-6,
                "span {:?} is taller than the pair's face",
                span.rect
            );
        }
        let at_first = spans
            .iter()
            .find(|span| span.start <= first.time && first.time < span.end)
            .expect("a span at the first detection");
        assert!(covers(at_first.rect, padded(first.rect)));
        let at_second = spans
            .iter()
            .find(|span| span.start <= second.time && second.time < span.end)
            .expect("a span at the second detection");
        assert!(
            covers(at_second.rect, padded(second.rect)),
            "the pair must cover the detection it rides to: {:?}",
            at_second.rect
        );
    }

    #[test]
    fn steady_size_contains_every_raw_detection() {
        let widths = [0.10, 0.12, 0.09, 0.11, 0.08, 0.115];
        let detections: Vec<Detection> = widths
            .iter()
            .enumerate()
            .map(|(index, &width)| {
                detection(
                    index as f64 * 0.1,
                    rect(0.40, 0.40, 0.40 + width, 0.40 + width),
                    0.9,
                )
            })
            .collect();
        let steady = steady_track(&detections, None);
        assert_eq!(steady.len(), detections.len());
        for (face, raw) in steady.iter().zip(&detections) {
            assert!(
                covers(face.rect, raw.rect),
                "steady {:?} must contain raw {:?}",
                face.rect,
                raw.rect
            );
            let width = face.rect.right - face.rect.left;
            let height = face.rect.bottom - face.rect.top;
            let own_width = raw.rect.right - raw.rect.left;
            let own_height = raw.rect.bottom - raw.rect.top;
            assert!(width >= own_width - 1e-9);
            assert!(height >= own_height - 1e-9);
            assert!(width <= own_width * STEADY_GROWTH_LIMIT + 1e-9);
            assert!(height <= own_height * STEADY_GROWTH_LIMIT + 1e-9);
        }
    }

    #[test]
    fn a_wobbling_track_gets_one_steady_size() {
        let widths = [0.10, 0.12, 0.09, 0.11, 0.08, 0.115];
        let detections: Vec<Detection> = widths
            .iter()
            .enumerate()
            .map(|(index, &width)| {
                detection(
                    index as f64 * 0.1,
                    rect(0.40, 0.40, 0.40 + width, 0.40 + width),
                    0.9,
                )
            })
            .collect();
        let steady = steady_track(&detections, None);
        let first = steady[0].rect;
        for face in &steady {
            assert!((face.rect.right - face.rect.left - (first.right - first.left)).abs() < 1e-9);
            assert!((face.rect.bottom - face.rect.top - (first.bottom - first.top)).abs() < 1e-9);
        }
    }

    #[test]
    fn a_zooming_face_keeps_following() {
        // A playing video zooms a face from 0.10 to 0.30 over two seconds.
        let detections: Vec<Detection> = (0..=20)
            .map(|index| {
                let width = 0.10 + 0.01 * index as f64;
                detection(
                    index as f64 * 0.1,
                    rect(0.40, 0.40, 0.40 + width, 0.40 + width),
                    0.9,
                )
            })
            .collect();
        let steady = steady_track(&detections, None);
        let width = |face: &SteadyFace| face.rect.right - face.rect.left;
        assert!(
            width(&steady[0]) <= 0.10 * STEADY_GROWTH_LIMIT + 1e-9,
            "the first box must stay within the growth limit"
        );
        assert!(
            width(&steady[steady.len() - 1]) >= 0.20,
            "the last box must follow the zoom"
        );
        for (face, raw) in steady.iter().zip(&detections) {
            assert!(covers(face.rect, raw.rect));
            let own_width = raw.rect.right - raw.rect.left;
            assert!(width(face) >= own_width - 1e-9);
            assert!(width(face) <= own_width * STEADY_GROWTH_LIMIT + 1e-9);
        }
    }

    /// A measured scroll moving `shift` per native frame, optionally with a
    /// classified viewport and a chosen confidence.
    fn scroll(
        shift: (f64, f64),
        frames: usize,
        viewport: Option<RedactionRect>,
        confidence: f64,
    ) -> ScrollMotion {
        let steps: Vec<motion::MotionStep> = std::iter::once(motion::MotionStep::default())
            .chain(std::iter::repeat(motion::MotionStep {
                shift,
                region: None,
                viewport,
                page_view: viewport,
                confidence,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            }))
            .take(frames)
            .collect();
        ScrollMotion::from_steps(1.0 / 60.0, steps)
    }

    fn span_at(spans: &[RedactionSpan], time: f64) -> Option<&RedactionSpan> {
        spans
            .iter()
            .find(|span| span.start <= time + 1e-9 && time < span.end - 1e-9)
    }

    #[test]
    fn a_face_entering_the_viewport_grows_then_rides_at_a_constant_size() {
        // A 1200 px frame: the face is 60 px tall (0.05) and starts below the
        // page, at top 1.2. The page scrolls 0.01 per frame, so the face's top
        // reaches the viewport bottom (0.95) at frame 25 and is fully inside
        // (with padding) at frame 31.
        let scroll = scroll((0.0, -0.01), 200, Some(rect(0.0, 0.0, 1.0, 0.95)), 0.9);
        let face = |top: f64| rect(0.50, top, 0.54, top + 0.05);
        let first = detection(40.0 / 60.0, face(0.80), 0.9);
        let second = detection(45.0 / 60.0, face(0.75), 0.9);
        let mut span_count = 0;
        let spans = track_spans(
            &track(vec![first, second]),
            2.5,
            Some(&scroll),
            1.0 / 60.0,
            &mut span_count,
        )
        .unwrap();

        // Nothing is drawn before the face reaches the viewing area. The
        // first revealed sliver is at most one frame's scroll plus the
        // padding that sits above the face, never a whole face.
        let first_drawn = spans.first().expect("some spans").start;
        assert!(
            first_drawn >= 23.0 / 60.0 - 1e-9,
            "a mask appears before the face reaches the viewport: {first_drawn}"
        );
        let first_height = spans[0].rect.bottom - spans[0].rect.top;
        assert!(
            // The first revealed sliver is at most one frame of scroll plus
            // the padding above the face. A steady box starts moving with the
            // measured offset, so it can land mid-scroll instead of exactly on
            // the viewport edge: 0.02 at 1200 px is 24 px, still no whole face.
            first_height <= 0.02,
            "the first early mask is face-sized, not a padded sliver: {first_height}"
        );

        // The revealed height grows one frame at a time, never stretching.
        let mut previous_height = 0.0;
        for frame in 25..31 {
            let span = span_at(&spans, frame as f64 / 60.0)
                .unwrap_or_else(|| panic!("a span at entry frame {frame}"));
            let height = span.rect.bottom - span.rect.top;
            assert!(
                height > previous_height,
                "entry heights must grow: frame {frame} {height} <= {previous_height}"
            );
            previous_height = height;
        }

        // Fully inside, the box keeps one size and its top follows the page
        // offset to within 1 px of the 1200 px frame.
        let full_height = {
            let span = span_at(&spans, 35.0 / 60.0).expect("a span once fully inside");
            span.rect.bottom - span.rect.top
        };
        assert!(full_height > 0.0);
        for frame in 32..60 {
            let span = span_at(&spans, frame as f64 / 60.0)
                .unwrap_or_else(|| panic!("a span at frame {frame}"));
            let height = span.rect.bottom - span.rect.top;
            assert!(
                (height - full_height).abs() < 1e-9,
                "the box stretched while riding: frame {frame} {height} vs {full_height}"
            );
            let expected_top = 1.2 - 0.01 * frame as f64 - 0.05 * PADDING;
            assert!(
                (span.rect.top * 1200.0 - expected_top * 1200.0).abs() <= 1.0,
                "frame {frame} top {} px, expected {} px",
                span.rect.top * 1200.0,
                expected_top * 1200.0
            );
        }
    }

    #[test]
    fn a_face_leaving_through_the_top_shrinks_and_stops_at_the_edge() {
        // The page scrolls up 0.01 per frame from a face at top 0.2. The
        // viewport starts at 0.05 (a fixed header), so the face is trimmed
        // from frame 15 and gone once its padded bottom passes 0.05.
        let scroll = scroll((0.0, -0.01), 200, Some(rect(0.0, 0.05, 1.0, 1.0)), 0.9);
        let face = |top: f64| rect(0.50, top, 0.54, top + 0.05);
        let first = detection(0.0, face(0.20), 0.9);
        let second = detection(5.0 / 60.0, face(0.15), 0.9);
        let mut span_count = 0;
        let spans = track_spans(
            &track(vec![first, second]),
            2.5,
            Some(&scroll),
            1.0 / 60.0,
            &mut span_count,
        )
        .unwrap();

        let mut previous_height = f64::MAX;
        for frame in 16..20 {
            let span = span_at(&spans, frame as f64 / 60.0)
                .unwrap_or_else(|| panic!("a span while leaving at frame {frame}"));
            let height = span.rect.bottom - span.rect.top;
            assert!(
                height < previous_height,
                "heights must shrink at the top edge: frame {frame} {height} >= {previous_height}"
            );
            previous_height = height;
        }
        let left = 23.0 / 60.0;
        assert!(
            spans.iter().all(|span| span.start < left - 1e-9),
            "a mask is still drawn after the face left the viewport"
        );
        // Every span stays as small as the face itself; none carries a long
        // union of the exit path.
        let padded_height = 0.05 * (1.0 + 2.0 * PADDING);
        for span in &spans {
            let height = span.rect.bottom - span.rect.top;
            assert!(
                height <= padded_height + 1e-9,
                "an exiting span stretched to {height} (face {padded_height})"
            );
        }
    }

    #[test]
    fn a_fast_unconfident_scroll_never_stretches_a_box() {
        // The page jumps 0.05 per frame but the estimate is not confident, so
        // the two detections six frames apart interpolate. The page shift must
        // not dilate the box: it stays at the detection's own size.
        let scroll = scroll((0.0, -0.05), 200, Some(rect(0.0, 0.0, 1.0, 1.0)), 0.1);
        let face = |top: f64| rect(0.40, top, 0.50, top + 0.10);
        let first = detection(0.0, face(0.60), 0.9);
        let second = detection(6.0 / 60.0, face(0.30), 0.9);
        let mut span_count = 0;
        let spans = track_spans(
            &track(vec![first, second]),
            1.0,
            Some(&scroll),
            1.0 / 60.0,
            &mut span_count,
        )
        .unwrap();
        let detection_height = 0.10 * (1.0 + 2.0 * PADDING);
        for span in &spans {
            let height = span.rect.bottom - span.rect.top;
            assert!(
                height <= 1.35 * detection_height,
                "a fast scroll stretched a span to {height}, over 1.35x {detection_height}"
            );
        }
    }

    /// Validate the adaptive face pass against the detector at the native
    /// frame rate on every frame of the whole clip, count faces scoring at
    /// least 0.6 that no mask active on that exact frame covers to 90%, list
    /// the frames that remain, and report the mask-to-face area ratio. The
    /// 3.5–8.0 s reversal and layout-jump window is reported separately.
    /// Ignored by default. The clip comes from `APEXSHOT_REDACT_CLIP` and the
    /// report is written to `apexshot-redact/validate.log` under the system
    /// temp directory; unset, the test prints a hint and returns.
    /// `APEXSHOT_REDACT_CLIP=<clip> cargo test --release --lib validate_scroll_coverage_on_clip -- --ignored --nocapture`
    #[test]
    #[ignore = "validates scroll coverage on a local clip"]
    fn validate_scroll_coverage_on_clip() {
        use super::super::motion;

        const EVIDENCE_START: f64 = 3.5;
        const EVIDENCE_END: f64 = 8.0;
        let log_path = scratch_dir().join("validate.log");

        // Every validator line goes to stderr and to the log file, so the
        // full report survives even when the harness truncates the run.
        let mut report = String::new();
        macro_rules! say {
            ($($arg:tt)*) => {{
                let line = format!($($arg)*);
                eprintln!("{line}");
                report.push_str(&line);
                report.push('\n');
            }};
        }

        let Some(clip) = validation_clip() else {
            say!("[validate] set APEXSHOT_REDACT_CLIP to the validation clip");
            let _ = std::fs::write(&log_path, &report);
            return;
        };
        let clip = clip.as_path();
        if !clip.exists() {
            say!("[validate] clip missing at {}", clip.display());
            let _ = std::fs::write(&log_path, &report);
            return;
        }
        let metadata = crate::recording::editor::ffmpeg::probe_metadata(clip)
            .expect("probe the validation clip");
        let duration = metadata.duration_seconds;
        let cancel = AtomicBool::new(false);
        let native_fps = if metadata.frame_rate > 1.0 {
            metadata.frame_rate
        } else {
            30.0
        };
        let motion = motion::analyze(clip, duration).expect("analyze the validation scroll");

        // The true page, in source pixels, for the spill report and for
        // clipping ground-truth faces before the coverage check. Never used to
        // clip against the estimate, which would hide an estimator error.
        let truth_page: Option<RedactionRect> = std::env::var("APEXSHOT_REDACT_PAGE")
            .ok()
            .and_then(|value| {
                let parts: Vec<f64> = value
                    .split(',')
                    .filter_map(|part| part.trim().parse().ok())
                    .collect();
                (parts.len() == 4).then(|| RedactionRect {
                    left: parts[0] / f64::from(metadata.width),
                    top: parts[1] / f64::from(metadata.height),
                    right: parts[2] / f64::from(metadata.width),
                    bottom: parts[3] / f64::from(metadata.height),
                })
            });

        // What the estimator decided during the reversal and the layout jump.
        let mut notable = 0usize;
        let mut frames_in_window = 0usize;
        let mut index = 0usize;
        while index as f64 / native_fps <= EVIDENCE_END {
            let t = index as f64 / native_fps;
            index += 1;
            if t < EVIDENCE_START {
                continue;
            }
            frames_in_window += 1;
            let Some(step) = motion.step_at(t) else {
                continue;
            };
            if step.cut || step.shift.1.abs() >= 0.02 || step.shift.0.abs() >= 0.02 {
                notable += 1;
                say!(
                    "[validate] motion t={t:.3} shift=({:.4},{:.4}) conf={:.2} cut={} moving={}",
                    step.shift.0,
                    step.shift.1,
                    step.confidence,
                    step.cut,
                    step.moving
                );
            }
        }
        say!(
            "[validate] window {EVIDENCE_START:.1}-{EVIDENCE_END:.1}s: {frames_in_window} native frames, \
             {notable} large shifts or cuts"
        );

        // One line per second: the area masks are clipped to, in source
        // pixels, so the classified viewport can be sanity-checked by hand.
        let mut second = 0usize;
        while second as f64 <= duration {
            let t = second as f64;
            match motion.viewport_at(t) {
                Some(viewport) => say!(
                    "[validate] viewport t={t:.0}s: x {}..{}, y {}..{} px",
                    (viewport.left * f64::from(metadata.width)).round() as u32,
                    (viewport.right * f64::from(metadata.width)).round() as u32,
                    (viewport.top * f64::from(metadata.height)).round() as u32,
                    (viewport.bottom * f64::from(metadata.height)).round() as u32,
                ),
                None => say!("[validate] viewport t={t:.0}s: none"),
            }
            second += 1;
        }

        // One line per second: the steady page rect the face masks are clipped
        // to, in source pixels.
        let mut second = 0usize;
        while second as f64 <= duration {
            let t = second as f64;
            match motion.page_at(t) {
                Some(page) => say!(
                    "[validate] page edges t={t:.0}s: x {}..{}, y {}..{} px",
                    (page.left * f64::from(metadata.width)).round() as i32,
                    (page.right * f64::from(metadata.width)).round() as i32,
                    (page.top * f64::from(metadata.height)).round() as i32,
                    (page.bottom * f64::from(metadata.height)).round() as i32,
                ),
                None => say!("[validate] page edges t={t:.0}s: none"),
            }
            second += 1;
        }

        // Capture the scanner's own detections per inferred frame, so a worst
        // frame can be compared against what YuNet saw in the scan pass.
        let mut scanner_detections: Vec<(f64, Vec<RedactionRect>)> = Vec::new();
        // Padded largest detection size of each mask returned, in order.
        let mut mask_sizes: Vec<(f64, f64)> = Vec::new();
        let scan_started = Instant::now();
        let masks = scan_faces_with_hits(
            clip,
            duration,
            &cancel,
            None,
            Some(&motion),
            Some(&mut scanner_detections),
            Some(&mut mask_sizes),
            |_, _, _| {},
        )
        .expect("scan the validation clip");
        let scan_seconds = scan_started.elapsed().as_secs_f64();
        let spans: usize = masks.iter().map(|mask| mask.spans.len()).sum();
        say!(
            "[validate] adaptive scan {scan_seconds:.2}s: {} masks, {spans} spans, {} inferred frames",
            masks.len(),
            scanner_detections.len()
        );

        // Ground truth always runs at the shipped long side, whatever the
        // scan's test-only override asks for, so the scan is compared against
        // the same detector it must match.
        let mut detector =
            load_face_detector_with_long_side(metadata.width, metadata.height, MODEL_LONG_SIDE)
                .expect("load the face detector");
        let (frame_width, frame_height) = (detector.frame_width, detector.frame_height);
        let filter = format!(
            "fps={native_fps}:start_time=0,scale={frame_width}:{frame_height}:flags=bilinear"
        );
        let mut child = crate::recording::editor::ffmpeg::ffmpeg_command()
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(clip)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-vf",
                filter.as_str(),
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start ffmpeg for validation");
        let mut stdout = child.stdout.take().expect("validation stdout");
        let frame_bytes = frame_width as usize * frame_height as usize * 3;
        let mut rgb = vec![0u8; frame_bytes];

        let (mut total, mut covered) = (0usize, 0usize);
        let (mut window_total, mut window_covered) = (0usize, 0usize);
        let mut ratios: Vec<f64> = Vec::new();
        let mut window_ratios: Vec<f64> = Vec::new();
        let mut worst: Vec<(f64, usize, usize, Vec<RedactionRect>)> = Vec::new();
        let mut uncovered_frames: Vec<(f64, usize)> = Vec::new();
        // The clip's whole-clip changed-pixel box: the area the scrolling
        // content occupies across the recording. Fixed UI never changes, so it
        // stays outside. Mask area that lands outside it sits over UI that
        // does not scroll with the page, which is exactly what a face riding
        // the scroll must not cover. Reported both against that independent
        // box and against the per-frame viewport the masks are clipped to.
        let mut clip_region: Option<RedactionRect> = None;
        for index in 0..=((duration * native_fps).ceil() as usize) {
            let Some(step) = motion.step_at(index as f64 / native_fps) else {
                continue;
            };
            let Some(region) = step.region else {
                continue;
            };
            clip_region = Some(clip_region.map_or(region, |seen| bounding_union(seen, region)));
        }
        say!("[validate] clip scroll region: {clip_region:?}");
        let mut outside_total = 0.0_f64;
        let mut viewport_outside_total = 0.0_f64;
        let mut mask_frames = 0usize;
        // Face-mask jitter: link the detector's truth faces across consecutive
        // native frames and measure how far the mask edges around a face move
        // relative to its own edges. A rigid box keeps those margins steady
        // while the page scrolls; a union of predictions makes them breathe
        // with the scroll speed.
        let mut previous_truth: Option<(f64, Vec<(RedactionRect, [f64; 4])>)> = None;
        let mut scrolling_jitter: Vec<f64> = Vec::new();
        let mut still_jitter: Vec<f64> = Vec::new();
        let mut worst_jitter: Vec<(f64, f64, RedactionRect)> = Vec::new();
        // Ground-truth faces per native frame, kept for the stretch and
        // early/late metrics computed against the exported masks afterwards.
        let mut truth_frames: Vec<(usize, Vec<RedactionRect>)> = Vec::new();
        let mut processed_frames = 0usize;
        // Size change per mask between consecutive frames while the page
        // moves and the box is clear of the page edge, and spill past the true
        // page for masks centred inside it.
        let mut previous_mask_rects: Vec<Option<RedactionRect>> = vec![None; masks.len()];
        let mut previous_time: Option<f64> = None;
        let mut size_changes: Vec<f64> = Vec::new();
        let mut size_over_8 = 0usize;
        let mut size_worst: Vec<(f64, f64, usize)> = Vec::new();
        let mut spill_frames = 0usize;
        let mut spill_edges = [0.0_f64; 4];
        let mut spill_worst: Vec<(f64, f64, usize)> = Vec::new();
        let frame_step_px = 1.0 / native_fps;
        let mut index = 0usize;
        loop {
            match read_frame(&mut stdout, &mut rgb, &cancel).expect("read validation frame") {
                FrameRead::EndBeforeFrame => break,
                FrameRead::Frame => {}
            }
            let frame_index = index;
            let t = frame_index as f64 / native_fps;
            index += 1;
            if t >= duration {
                break;
            }
            processed_frames += 1;
            // Mask area on each native frame that lands off the scrolling
            // content, whether it is over fixed UI or past the page.
            let mut mask_frame_outside = 0.0_f64;
            let mut mask_frame_viewport_outside = 0.0_f64;
            let mut active_masks = 0usize;
            let width_px = f64::from(metadata.width);
            let height_px = f64::from(metadata.height);
            let previous_t = t - frame_step_px;
            let moving = motion.is_moving(t, 0.0) || (t > 0.0 && motion.is_moving(previous_t, 0.0));
            // A box within 20 px of the true page or of the frame edge can
            // shrink or grow because the page clip trims it, not because the
            // mask breathed: leave those pairs out of the size report.
            let edge_band = |rect: RedactionRect| {
                let band_x = 20.0 / width_px;
                let band_y = 20.0 / height_px;
                let frame = rect.left <= band_x
                    || rect.right >= 1.0 - band_x
                    || rect.top <= band_y
                    || rect.bottom >= 1.0 - band_y;
                let page = truth_page.is_some_and(|page| {
                    rect.left <= page.left + band_x
                        || rect.right >= page.right - band_x
                        || rect.top <= page.top + band_y
                        || rect.bottom >= page.bottom - band_y
                });
                frame || page
            };
            let mut frame_spill = 0.0_f64;
            let mut frame_spill_mask = 0usize;
            for (mask_index, mask) in masks.iter().enumerate() {
                // A microsecond inside the frame, as the preview samples it: at an
                // exact boundary `rect_at` unions two frames and flatters coverage.
                let Some(rect) = mask.rect_at(t + 1e-6) else {
                    previous_mask_rects[mask_index] = None;
                    continue;
                };
                active_masks += 1;
                let area = rect_area(rect);
                if let Some(region) = clip_region {
                    mask_frame_outside += area - intersection_area(rect, region);
                }
                if let Some(viewport) = motion.viewport_at(t) {
                    mask_frame_viewport_outside += area - intersection_area(rect, viewport);
                }
                // Size change per frame while the page moves and the box is
                // clear of the page edge, in source pixels.
                if moving {
                    if let (Some(previous), Some(_)) =
                        (previous_mask_rects[mask_index], previous_time)
                    {
                        if !edge_band(rect) && !edge_band(previous) {
                            let width_change =
                                ((rect.right - rect.left) - (previous.right - previous.left)).abs()
                                    * width_px;
                            let height_change =
                                ((rect.bottom - rect.top) - (previous.bottom - previous.top)).abs()
                                    * height_px;
                            let change = width_change.max(height_change);
                            size_changes.push(change);
                            if change > 8.0 {
                                size_over_8 += 1;
                            }
                            size_worst.push((change, t, mask_index));
                        }
                    }
                }
                // Spill past the true page, for masks the viewer sees on it.
                if let Some(page) = truth_page {
                    if centre_in_page(rect, page) {
                        let edges = [
                            (page.left - rect.left).max(0.0) * width_px,
                            (rect.right - page.right).max(0.0) * width_px,
                            (page.top - rect.top).max(0.0) * height_px,
                            (rect.bottom - page.bottom).max(0.0) * height_px,
                        ];
                        for (edge, value) in spill_edges.iter_mut().zip(edges) {
                            *edge = edge.max(value);
                        }
                        let spill = edges.into_iter().fold(0.0_f64, f64::max);
                        if spill > frame_spill {
                            frame_spill = spill;
                            frame_spill_mask = mask_index;
                        }
                    }
                }
                previous_mask_rects[mask_index] = Some(rect);
            }
            if frame_spill > 20.0 {
                spill_frames += 1;
            }
            if frame_spill > 0.0 {
                spill_worst.push((frame_spill, t, frame_spill_mask));
            }
            previous_time = Some(t);
            if active_masks > 0 {
                outside_total += mask_frame_outside;
                viewport_outside_total += mask_frame_viewport_outside;
                mask_frames += 1;
            }
            // Every native frame of the whole clip: slowing playback to single
            // frames must not reveal anything.
            let in_window = (EVIDENCE_START..=EVIDENCE_END).contains(&t);
            let detections: Vec<ScoredRect> = detector
                .detect(&rgb)
                .expect("validate detection")
                .into_iter()
                .filter(|detection| detection.score >= SCORE_MIN)
                .collect();
            if detections.is_empty() {
                // A detection-free frame breaks the link: jitter is measured
                // between faces seen on consecutive frames.
                previous_truth = None;
                continue;
            }
            truth_frames.push((
                frame_index,
                detections.iter().map(|detection| detection.rect).collect(),
            ));
            let mut frame_total = 0usize;
            let mut frame_covered = 0usize;
            let mut uncovered_rects: Vec<RedactionRect> = Vec::new();
            for detection in &detections {
                // A face on the true page is checked only over the part of it
                // the page shows. A face outside it is checked whole.
                let face = match truth_page {
                    Some(page) if centre_in_page(detection.rect, page) => {
                        motion::overlap(detection.rect, page).unwrap_or(detection.rect)
                    }
                    _ => detection.rect,
                };
                let mut best = 0.0;
                let mut best_area = 0.0;
                for mask in &masks {
                    if let Some(cover) = mask.rect_at(t + 1e-6) {
                        let coverage = face_coverage(cover, face);
                        if coverage > best {
                            best = coverage;
                            best_area = rect_area(cover);
                        }
                    }
                }
                total += 1;
                frame_total += 1;
                let is_covered = best >= 0.90;
                if is_covered {
                    covered += 1;
                    frame_covered += 1;
                } else {
                    uncovered_rects.push(face);
                }
                if in_window {
                    window_total += 1;
                    if is_covered {
                        window_covered += 1;
                    }
                }
                if best > 0.0 {
                    let ratio = best_area / rect_area(face).max(1e-9);
                    ratios.push(ratio);
                    if in_window {
                        window_ratios.push(ratio);
                    }
                }
            }
            // Margin of the union of every mask intersecting this face, in
            // source pixels: mask edge minus face edge on each side.
            let truth: Vec<(RedactionRect, [f64; 4])> = detections
                .iter()
                .filter_map(|detection| {
                    let face = detection.rect;
                    let mut cover: Option<RedactionRect> = None;
                    for mask in &masks {
                        if let Some(rect) = mask.rect_at(t + 1e-6) {
                            if intersection_area(rect, face) > 0.0 {
                                cover = Some(cover.map_or(rect, |seen| bounding_union(seen, rect)));
                            }
                        }
                    }
                    cover.map(|cover| {
                        (
                            face,
                            [
                                (cover.left - face.left) * f64::from(metadata.width),
                                (cover.top - face.top) * f64::from(metadata.height),
                                (cover.right - face.right) * f64::from(metadata.width),
                                (cover.bottom - face.bottom) * f64::from(metadata.height),
                            ],
                        )
                    })
                })
                .collect();
            if let Some((previous_time, previous)) = &previous_truth {
                // Only a face present on the preceding native frame is the
                // same face; one that reappears after a gap is a fresh track.
                if (t - previous_time).abs() <= 1.5 / native_fps {
                    let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
                    for (current_index, (face, _)) in truth.iter().enumerate() {
                        let (face_x, face_y) = rect_center(*face);
                        let face_width = face.right - face.left;
                        let face_height = face.bottom - face.top;
                        for (previous_index, (other, _)) in previous.iter().enumerate() {
                            let ratio_width =
                                face_width.max(1e-9) / (other.right - other.left).max(1e-9);
                            let ratio_height =
                                face_height.max(1e-9) / (other.bottom - other.top).max(1e-9);
                            if !(MIN_SIZE_RATIO..=MAX_SIZE_RATIO).contains(&ratio_width)
                                || !(MIN_SIZE_RATIO..=MAX_SIZE_RATIO).contains(&ratio_height)
                            {
                                continue;
                            }
                            let (other_x, other_y) = rect_center(*other);
                            let distance =
                                ((face_x - other_x).powi(2) + (face_y - other_y).powi(2)).sqrt();
                            if distance > MATCH_DISTANCE_SIDES * face_width.max(face_height) {
                                continue;
                            }
                            candidates.push((distance, current_index, previous_index));
                        }
                    }
                    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let mut used_current = vec![false; truth.len()];
                    let mut used_previous = vec![false; previous.len()];
                    for (_, current_index, previous_index) in candidates {
                        if used_current[current_index] || used_previous[previous_index] {
                            continue;
                        }
                        used_current[current_index] = true;
                        used_previous[previous_index] = true;
                        let (face, margins) = &truth[current_index];
                        let (_, previous_margins) = &previous[previous_index];
                        let jitter = (0..4)
                            .map(|side| (margins[side] - previous_margins[side]).abs())
                            .fold(0.0_f64, f64::max);
                        let scrolling =
                            motion.is_moving(t, 0.0) || motion.is_moving(*previous_time, 0.0);
                        if scrolling {
                            scrolling_jitter.push(jitter);
                        } else {
                            still_jitter.push(jitter);
                        }
                        worst_jitter.push((t, jitter, *face));
                    }
                }
            }
            previous_truth = Some((t, truth));
            let frame_uncovered = frame_total - frame_covered;
            if frame_total > 0 {
                worst.push((t, frame_uncovered, frame_total, uncovered_rects));
            }
            if frame_uncovered > 0 {
                uncovered_frames.push((t, frame_uncovered));
            }
        }
        let _ = child.kill();
        let _ = child.wait();

        let coverage = |covered: usize, total: usize| {
            if total == 0 {
                0.0
            } else {
                covered as f64 / total as f64
            }
        };
        let mean = |values: &[f64]| {
            if values.is_empty() {
                0.0
            } else {
                values.iter().sum::<f64>() / values.len() as f64
            }
        };
        let percentile = |values: &[f64], percent: usize| {
            if values.is_empty() {
                return 0.0;
            }
            let mut sorted = values.to_vec();
            sorted.sort_by(f64::total_cmp);
            let index = (sorted.len() * percent / 100).min(sorted.len() - 1);
            sorted[index]
        };

        // Stretch and early/late metrics, computed against the same masks the
        // export draws. Each mask's active span is one span-frame; its height
        // and width are compared with that mask's largest padded detection
        // size, stored by the scan when the mask was built. A mask-frame that
        // overlaps no ground-truth face within two frames is early or late and
        // is counted separately.
        let mut span_height_ratios: Vec<f64> = Vec::new();
        let mut span_width_ratios: Vec<f64> = Vec::new();
        let mut span_over = 0usize;
        let mut span_frames = 0usize;
        let mut span_checked = 0usize;
        let mut span_worst = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, None, 0usize);
        let mut early_late_moving = 0usize;
        let mut early_late_still = 0usize;
        let mut early_late_worst: Vec<(f64, bool)> = Vec::new();
        for frame_index in 0..processed_frames {
            let t = frame_index as f64 / native_fps;
            let nearest = truth_frames
                .iter()
                .filter(|(index, _)| (*index as isize - frame_index as isize).abs() <= 2)
                .min_by_key(|(index, _)| (*index as isize - frame_index as isize).abs());
            let nearest_faces: &[RedactionRect] =
                nearest.map_or(&[], |(_, faces)| faces.as_slice());
            let moving = motion.is_moving(t, 0.0);
            for (mask_index, mask) in masks.iter().enumerate() {
                let Some(span) = mask
                    .spans
                    .iter()
                    .find(|span| span.start <= t + 1e-9 && t < span.end - 1e-9)
                else {
                    continue;
                };
                span_frames += 1;
                // A mask whose box overlaps no ground-truth face within two
                // frames is early or late, whichever way the page moved, and
                // is reported separately from the stretch measurement.
                let touches_truth = nearest_faces
                    .iter()
                    .any(|face| intersection_area(span.rect, *face) > 0.0);
                if !touches_truth {
                    if moving {
                        early_late_moving += 1;
                    } else {
                        early_late_still += 1;
                    }
                    early_late_worst.push((t, moving));
                }
                // A span is stretched when it grows past the face its track
                // describes: the largest padded detection of this mask, stored
                // by the scan in mask order. A face that legitimately resizes
                // during the clip keeps that frame's box within the reference;
                // only a box past every detection is a stretch.
                let (reference_width, reference_height) =
                    mask_sizes.get(mask_index).copied().unwrap_or((0.0, 0.0));
                if reference_height <= 0.0 || reference_width <= 0.0 {
                    continue;
                }
                span_checked += 1;
                let height_ratio = (span.rect.bottom - span.rect.top) / reference_height;
                let width_ratio = (span.rect.right - span.rect.left) / reference_width;
                span_height_ratios.push(height_ratio);
                span_width_ratios.push(width_ratio);
                let ratio = height_ratio.max(width_ratio);
                if ratio > 1.35 {
                    span_over += 1;
                }
                if ratio > span_worst.0 {
                    span_worst = (
                        ratio,
                        t,
                        height_ratio,
                        width_ratio,
                        Some(span.rect),
                        mask_index,
                    );
                }
            }
        }
        say!(
            "[validate] span stretch: {span_over}/{span_checked} checked span-frames over 1.35x \
             ({span_frames} span-frames, {} early/late); \
             height p95 {:.2}, max {:.2}; width p95 {:.2}, max {:.2}",
            early_late_moving + early_late_still,
            percentile(&span_height_ratios, 95),
            span_height_ratios.iter().copied().fold(0.0, f64::max),
            percentile(&span_width_ratios, 95),
            span_width_ratios.iter().copied().fold(0.0, f64::max),
        );
        say!(
            "[validate] worst stretch t={:.3}: height {:.2}x, width {:.2}x rect {:?}",
            span_worst.1,
            span_worst.2,
            span_worst.3,
            span_worst.4
        );
        if let Some(rect) = span_worst.4 {
            let worst_time = span_worst.1;
            let worst_frame = (worst_time * native_fps).round() as usize;
            say!(
                "[diag] worst stretch mask {} at t={worst_time:.3} rect {rect:?}",
                span_worst.5
            );
            for (time, faces) in truth_frames
                .iter()
                .filter(|(index, _)| (*index as isize - worst_frame as isize).abs() <= 2)
            {
                for face in faces {
                    say!(
                        "[diag]  truth t={:.4} face {face:?} h={:.4} w={:.4}",
                        *time,
                        face.bottom - face.top,
                        face.right - face.left
                    );
                }
            }
            for (time, faces) in scanner_detections
                .iter()
                .filter(|(time, _)| (*time - worst_time).abs() <= 2.0 / native_fps + 1e-9)
            {
                for face in faces {
                    say!(
                        "[diag]  scan t={time:.4} detection {face:?} h={:.4} w={:.4}",
                        face.bottom - face.top,
                        face.right - face.left
                    );
                }
            }
        }
        say!(
            "[validate] mask-frames overlapping no truth face within 2 frames: \
             {early_late_moving} moving, {early_late_still} still"
        );
        early_late_worst.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (t, moving) in early_late_worst.iter().take(8) {
            say!("[validate] early/late t={t:.3} moving={moving}");
        }
        worst.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.total_cmp(&b.0)));
        for (t, uncovered, count, _) in worst.iter().take(8) {
            say!("[validate] worst t={t:.3} uncovered={uncovered}/{count}");
        }

        // Worst-frame forensics: whether the scan's YuNet ran on this exact
        // frame, what it saw, and which mask spans were active at this time.
        for (t, _, _, rects) in worst.iter().take(5) {
            let frame_index = (t * native_fps).round() as usize;
            let step = motion.step_at(*t);
            say!(
                "[diag] frame t={t:.4} idx={frame_index} moving_raw={} moving_pad={} step={step:?}",
                motion.is_moving(*t, 0.0),
                motion.is_moving(*t, MOVING_RANGE_PAD_FRAMES / native_fps)
            );
            say!("[diag]  viewport at t={t:.4}: {:?}", motion.viewport_at(*t));
            match scanner_detections
                .iter()
                .find(|(time, _)| (time - t).abs() <= 1e-6)
            {
                Some((_, scanner_rects)) => {
                    say!(
                        "[diag]  scanner inferred this frame: {} detections",
                        scanner_rects.len()
                    );
                    for rect in scanner_rects {
                        say!("[diag]    scanner rect {rect:?}");
                    }
                }
                None => {
                    let nearest = scanner_detections
                        .iter()
                        .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()));
                    match nearest {
                        Some((time, _)) => say!(
                            "[diag]  scanner did NOT infer this frame; nearest inferred {:.4}s away",
                            time - t
                        ),
                        None => say!("[diag]  scanner inferred no frames"),
                    }
                }
            }
            say!("[diag]  active mask spans at t:");
            let mut active = 0usize;
            for (mask_index, mask) in masks.iter().enumerate() {
                for span in &mask.spans {
                    if span.start <= *t && *t < span.end {
                        active += 1;
                        say!(
                            "[diag]    mask {mask_index} span [{:.4},{:.4}) rect {:?}",
                            span.start,
                            span.end,
                            span.rect
                        );
                    }
                }
            }
            if active == 0 {
                say!("[diag]    none");
            }
            for (rect_index, face) in rects.iter().enumerate() {
                let mut best = 0.0;
                let mut best_mask = None;
                for (mask_index, mask) in masks.iter().enumerate() {
                    if let Some(cover) = mask.rect_at(*t + 1e-6) {
                        let coverage = face_coverage(cover, *face);
                        if coverage > best {
                            best = coverage;
                            best_mask = Some(mask_index);
                        }
                    }
                }
                say!(
                    "[diag]  uncovered {rect_index} rect {face:?} best_coverage={best:.3} \
                     best_mask={best_mask:?}"
                );
            }
        }

        for (t, uncovered) in uncovered_frames.iter().take(200) {
            say!("[validate] uncovered frame t={t:.4} faces={uncovered}");
        }
        say!(
            "[validate] all native frames: {covered}/{total} detections covered \
             ({:.1}% at >=90% area), {} uncovered on {} frames",
            coverage(covered, total) * 100.0,
            total - covered,
            uncovered_frames.len()
        );
        say!(
            "[validate] window {EVIDENCE_START:.1}-{EVIDENCE_END:.1}s: \
             {window_covered}/{window_total} covered ({:.1}%)",
            coverage(window_covered, window_total) * 100.0
        );
        say!(
            "[validate] mask/face area ratio: mean {:.2}, p95 {:.2}, max {:.2} \
             (window mean {:.2}, p95 {:.2})",
            mean(&ratios),
            percentile(&ratios, 95),
            ratios.iter().copied().fold(0.0, f64::max),
            mean(&window_ratios),
            percentile(&window_ratios, 95),
        );
        let mut jitter_line = |label: &str, values: &[f64]| {
            say!(
                "[validate] mask jitter {label}: {} pairs, mean {:.3} px, p95 {:.3} px, \
                 max {:.3} px",
                values.len(),
                mean(values),
                percentile(values, 95),
                values.iter().copied().fold(0.0, f64::max),
            );
        };
        jitter_line("scrolling frames", &scrolling_jitter);
        jitter_line("still frames", &still_jitter);
        worst_jitter.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (t, jitter, face) in worst_jitter.iter().take(10) {
            say!("[validate] jitter worst t={t:.3} change={jitter:.2} px face={face:?}");
        }
        say!(
            "[validate] mask area outside the clip's scroll region: {outside_total:.2} total, \
             {:.3} mean over {mask_frames} frames with a mask; outside the per-frame viewport: \
             {viewport_outside_total:.2} total, {:.3} mean",
            outside_total / mask_frames.max(1) as f64,
            viewport_outside_total / mask_frames.max(1) as f64,
        );
        say!(
            "[validate] size change per frame: median {:.1} px, p95 {:.1} px, max {:.1} px, \
             {} pairs, {} over 8 px",
            percentile(&size_changes, 50),
            percentile(&size_changes, 95),
            size_changes.iter().copied().fold(0.0, f64::max),
            size_changes.len(),
            size_over_8,
        );
        size_worst.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
        for (change, t, mask) in size_worst.iter().take(10) {
            say!("[validate] size change worst t={t:.3} change={change:.1} px mask={mask}");
        }
        if truth_page.is_some() {
            say!(
                "[validate] page spill: {spill_frames} frames over 20 px; max left {:.1} px, \
                 right {:.1} px, top {:.1} px, bottom {:.1} px",
                spill_edges[0],
                spill_edges[1],
                spill_edges[2],
                spill_edges[3],
            );
            spill_worst.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
            for (spill, t, mask) in spill_worst.iter().take(10) {
                say!("[validate] page spill worst t={t:.3} spill={spill:.1} px mask={mask}");
            }
        } else {
            say!("[validate] page spill: set APEXSHOT_REDACT_PAGE=\"x0,y0,x1,y1\" in px");
        }
        say!(
            "[validate] before/after: the previous export is the evidence contact sheet; \
             a second build of the old code does not fit the test budget"
        );
        if let Err(error) = std::fs::write(&log_path, &report) {
            eprintln!("[validate] could not write {}: {error}", log_path.display());
        }
        assert!(total > 0, "validation found no detections on the clip");
        assert_eq!(
            total - covered,
            0,
            "{} detections scoring >= 0.6 are uncovered (see the frame list)",
            total - covered
        );
    }

    fn face_coverage(cover: RedactionRect, face: RedactionRect) -> f64 {
        let width = (cover.right.min(face.right) - cover.left.max(face.left)).max(0.0);
        let height = (cover.bottom.min(face.bottom) - cover.top.max(face.top)).max(0.0);
        let area = (face.right - face.left).max(1e-9) * (face.bottom - face.top).max(1e-9);
        width * height / area
    }

    /// Run the face detector over every frame of a Solid export and require it
    /// to find nothing: a Solid mask fills the face with an opaque colour, so
    /// any detection left in the export is a leak. Unlike the paired check,
    /// this needs no source matching, so it holds when the editor retimed the
    /// export.
    fn check_faces_in_export_only(export: &Path) {
        let metadata =
            crate::recording::editor::ffmpeg::probe_metadata(export).expect("probe the export");
        let native_fps = if metadata.frame_rate > 1.0 {
            metadata.frame_rate
        } else {
            30.0
        };
        let cancel = AtomicBool::new(false);
        let mut detector =
            load_face_detector(metadata.width, metadata.height).expect("load the face detector");
        let (width, height) = (detector.frame_width, detector.frame_height);
        let filter = format!("scale={width}:{height}:flags=bilinear");
        let mut child = crate::recording::editor::ffmpeg::ffmpeg_command()
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(export)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-fps_mode",
                "passthrough",
                "-vf",
                filter.as_str(),
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start ffmpeg for the export-only check");
        let mut stdout = child.stdout.take().expect("export stdout");
        let frame_bytes = width as usize * height as usize * 3;
        let mut rgb = vec![0u8; frame_bytes];
        let (mut frames, mut faces) = (0usize, 0usize);
        loop {
            match read_frame(&mut stdout, &mut rgb, &cancel).expect("read export frame") {
                FrameRead::EndBeforeFrame => break,
                FrameRead::Frame => {}
            }
            let t = frames as f64 / native_fps;
            frames += 1;
            for detection in detector.detect(&rgb).expect("export detection") {
                if detection.score < 0.6f32 {
                    continue;
                }
                faces += 1;
                let r = detection.rect;
                eprintln!(
                    "[export-only] frame {} t={t:.3} score={:.2} rect=({:.3},{:.3},{:.3},{:.3})",
                    frames - 1,
                    detection.score,
                    r.left,
                    r.top,
                    r.right,
                    r.bottom
                );
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("[export-only] {frames} frames at {native_fps:.3} fps: {faces} faces detected");
        assert_eq!(faces, 0, "{faces} faces are detectable in the export");
    }

    /// Check every native frame of an exported file. Paired mode, with
    /// `APEXSHOT_REDACT_SOURCE` set, runs the detector on the source frame and
    /// requires each face (score at least 0.6) to be changed in the export
    /// across the inner 2x2 cells of a 4x4 grid, or to keep at most half its
    /// detail (gradient energy) there. Detection on the export itself is no
    /// measure, since YuNet still finds faces through Blur.
    ///
    /// Export-only mode, with the source unset, runs the detector on every
    /// decoded frame of the export alone and requires it to find nothing. A
    /// Solid mask hides a face completely, so a face the detector still finds
    /// there is a leak; that reading survives the editor slowing part of the
    /// video, which changes frame timing so frames cannot be paired with the
    /// source. Ignored by default.
    ///
    /// `APEXSHOT_REDACT_SOURCE=<clip> APEXSHOT_REDACT_EXPORT=<file> cargo test --release --lib detect_faces_in_export -- --ignored --nocapture`
    ///
    /// `APEXSHOT_REDACT_EXPORT=<file> cargo test --release --lib detect_faces_in_export -- --ignored --nocapture`
    #[test]
    #[ignore = "checks a local exported file"]
    fn detect_faces_in_export() {
        let source = std::env::var_os("APEXSHOT_REDACT_SOURCE").map(PathBuf::from);
        let Some(export) = std::env::var_os("APEXSHOT_REDACT_EXPORT").map(PathBuf::from) else {
            eprintln!(
                "[export] set APEXSHOT_REDACT_EXPORT to the exported file, plus \
                 APEXSHOT_REDACT_SOURCE for the paired check"
            );
            return;
        };
        let Some(source) = source else {
            check_faces_in_export_only(&export);
            return;
        };
        // A cell whose mean absolute difference is below this is unchanged;
        // re-encoding alone stays around 1-2.
        let threshold: f64 = std::env::var("APEXSHOT_REDACT_CELL_DIFF")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(4.0);
        let source = Path::new(&source);
        let export = Path::new(&export);
        let metadata =
            crate::recording::editor::ffmpeg::probe_metadata(source).expect("probe the source");
        let native_fps = if metadata.frame_rate > 1.0 {
            metadata.frame_rate
        } else {
            30.0
        };
        let cancel = AtomicBool::new(false);
        let mut detector =
            load_face_detector(metadata.width, metadata.height).expect("load the face detector");
        let (width, height) = (detector.frame_width, detector.frame_height);
        let filter = format!("scale={width}:{height}:flags=bilinear");
        let decode = |clip: &Path| {
            crate::recording::editor::ffmpeg::ffmpeg_command()
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(clip)
                .args([
                    "-map",
                    "0:v:0",
                    "-an",
                    "-sn",
                    "-dn",
                    "-fps_mode",
                    "passthrough",
                    "-vf",
                    filter.as_str(),
                    "-pix_fmt",
                    "rgb24",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start ffmpeg for the export check")
        };
        let mut source_child = decode(source);
        let mut export_child = decode(export);
        let mut source_out = source_child.stdout.take().expect("source stdout");
        let mut export_out = export_child.stdout.take().expect("export stdout");
        let frame_bytes = width as usize * height as usize * 3;
        let (mut src, mut exp) = (vec![0u8; frame_bytes], vec![0u8; frame_bytes]);
        let (mut frames, mut faces, mut uncovered) = (0usize, 0usize, 0usize);
        let mut weakest = f64::MAX;
        loop {
            let a = read_frame(&mut source_out, &mut src, &cancel).expect("read source frame");
            let b = read_frame(&mut export_out, &mut exp, &cancel).expect("read export frame");
            if matches!(a, FrameRead::EndBeforeFrame) || matches!(b, FrameRead::EndBeforeFrame) {
                break;
            }
            let t = frames as f64 / native_fps;
            frames += 1;
            for detection in detector.detect(&src).expect("source detection") {
                if detection.score < SCORE_MIN {
                    continue;
                }
                faces += 1;
                let r = detection.rect;
                let x0 = (r.left.max(0.0) * width as f64) as usize;
                let x1 = ((r.right.min(1.0) * width as f64) as usize).min(width as usize);
                let y0 = (r.top.max(0.0) * height as f64) as usize;
                let y1 = ((r.bottom.min(1.0) * height as f64) as usize).min(height as usize);
                let mut min_cell = f64::MAX;
                for cy in 0..4 {
                    for cx in 0..4 {
                        let (ax, bx) = (x0 + (x1 - x0) * cx / 4, x0 + (x1 - x0) * (cx + 1) / 4);
                        let (ay, by) = (y0 + (y1 - y0) * cy / 4, y0 + (y1 - y0) * (cy + 1) / 4);
                        let (mut sum, mut count) = (0u64, 0u64);
                        for y in ay..by {
                            for x in ax..bx {
                                let at = (y * width as usize + x) * 3;
                                for c in 0..3 {
                                    sum += src[at + c].abs_diff(exp[at + c]) as u64;
                                }
                                count += 3;
                            }
                        }
                        // Only the inner 2x2 cells are the face itself; the
                        // outer ring often runs over a thumbnail's border or a
                        // header the mask rightly leaves alone.
                        let inner = (1..3).contains(&cx) && (1..3).contains(&cy);
                        if count > 0 && inner {
                            min_cell = min_cell.min(sum as f64 / count as f64);
                        }
                    }
                }
                // Blur on a dark, low-contrast face changes few values but
                // removes its detail: compare gradient energy in the core.
                let detail = |rgb: &[u8]| {
                    let (ax, bx) = (x0 + (x1 - x0) / 4, x0 + (x1 - x0) * 3 / 4);
                    let (ay, by) = (y0 + (y1 - y0) / 4, y0 + (y1 - y0) * 3 / 4);
                    let luma = |x: usize, y: usize| {
                        let at = (y * width as usize + x) * 3;
                        rgb[at] as f64 * 0.299
                            + rgb[at + 1] as f64 * 0.587
                            + rgb[at + 2] as f64 * 0.114
                    };
                    let mut energy = 0.0;
                    for y in ay..by.saturating_sub(1) {
                        for x in ax..bx.saturating_sub(1) {
                            energy += (luma(x + 1, y) - luma(x, y)).abs()
                                + (luma(x, y + 1) - luma(x, y)).abs();
                        }
                    }
                    energy
                };
                let detail_ratio = detail(&exp) / detail(&src).max(1e-9);
                weakest = weakest.min(min_cell);
                if min_cell < threshold && detail_ratio > 0.5 {
                    uncovered += 1;
                    eprintln!(
                        "[export] uncovered frame {} t={t:.3} score={:.2} min_cell={min_cell:.2} detail={detail_ratio:.2} rect=({:.3},{:.3},{:.3},{:.3})",
                        frames - 1, detection.score, r.left, r.top, r.right, r.bottom
                    );
                }
            }
        }
        let _ = source_child.kill();
        let _ = export_child.kill();
        eprintln!(
            "[export] {frames} frames at {native_fps:.3} fps: {faces} source faces, \
             {uncovered} uncovered (cell diff < {threshold}), weakest cell {weakest:.2}"
        );
        assert_eq!(
            uncovered, 0,
            "{uncovered} faces are unchanged in the export"
        );
    }
}
