//! Private-text detection for video redaction.
//!
//! The scan samples two frames per second with ffmpeg, runs the bundled
//! PP-OCRv6 tiny detector and recognizer over each new frame, and keeps only
//! values the sensitive matchers recognize. Unchanged frames are skipped by
//! comparing a small grayscale thumbnail with the last frame that was read,
//! and two to four samples run at once, which keeps a mostly static screen
//! recording fast.

use super::motion::ScrollMotion;
use super::scanner::{frame_align_spans_exact, scan_core_count, DecodeGrid, ScanGate};
use super::sensitive::{find_sensitive_detailed, rule_is_weak};
use super::{
    build_scan_frame, RedactionKind, RedactionMask, RedactionRect, RedactionSpan, ScanCounts,
    ScanFrame, ScanHit,
};
use anyhow::Context;
use image::imageops::FilterType;
use image::RgbImage;
use rten_imageproc::{find_contours, min_area_rect, simplify_polygon, BoundingRect, RetrievalMode};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::ops::Range;
use std::path::Path;
use std::process::{ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Decoded frames per second for the text pass. A moving page is recognized on
/// every one of them, so a value that enters, leaves or crosses the frame
/// between half-second samples still gets a track. Still pages only process
/// every [`STILL_STRIDE`]-th frame, keeping the old half-second cadence.
const SAMPLE_RATE: f64 = 10.0;
/// Decoded frames per processed sample while the page is still.
const STILL_STRIDE: usize = 5;
/// How far either side of a measured moving step a sample still counts as
/// moving, so the first and last frames of a scroll are recognized densely.
const MOVING_PAD: f64 = 0.1;
/// Text sampling interval while the page is still. Screen recordings change
/// slowly, so half a second finds new text quickly without re-reading every
/// frame.
const STEP: f64 = STILL_STRIDE as f64 / SAMPLE_RATE;
/// Cap the decoded width so small UI text stays legible without paying for a
/// full 4K OCR pass.
const MAX_WIDTH: u32 = 1920;
/// Long side the detector runs at. The detector is fully convolutional; a
/// shorter side loses real UI text, so 800 is the floor.
const DETECT_SIDE: u32 = 800;
/// Detector probability threshold for text pixels.
const DETECT_THRESHOLD: f32 = 0.3;
/// Detector input sides are rounded up to this multiple.
const DETECT_GRID: usize = 32;
/// Boxes are grown by this many detector pixels before they are scaled back,
/// so ascenders and descenders stay inside a line's crop.
const DETECT_EXPAND_PX: f32 = 6.0;
/// Boxes smaller than this are noise and never reach recognition.
const DETECT_MIN_WIDTH: i32 = 8;
const DETECT_MIN_HEIGHT: i32 = 6;
/// ImageNet normalization the detector expects, applied after scaling to
/// `0.0..=1.0` in RGB order.
const DETECT_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DETECT_STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Height every recognition crop is resized to, as baked into the model.
const REC_HEIGHT: usize = 48;
/// Recognition crops per model call.
const REC_BATCH: usize = 64;
/// Recognition crops are padded up to a multiple of this width, and only crops
/// of one padded width share a model call. A line's reading then depends on
/// the line alone, never on which other lines it happened to be batched with.
const REC_WIDTH_BUCKET: usize = 32;
/// Cap on a recognition crop's width, in the model's 48-high space. Long
/// emails and tokens are exactly what the scan exists to catch; a 768 cap lost
/// four of them in the ground-truth set. 1200 clips the 1227-pixel github row
/// and loses it, so 1280 is the smallest cap that keeps every row; the widest
/// row measured (1706) still reads downscaled, and the clip's serial text pass
/// drops from 22.2 s at 1600 to 20.7 s.
const REC_MAX_WIDTH: usize = 1280;
/// Env var that overrides the number of frames in flight, for measurement.
const TEXT_WORKERS_ENV: &str = "APEXSHOT_REDACT_TEXT_WORKERS";
/// Most frames in flight at once. Each frame already keeps several RTen
/// threads busy, so more workers stop helping and start contending.
const MAX_TEXT_WORKERS: usize = 4;
/// A line narrower than this many characters at the detected line height
/// cannot hold any target the matchers recognize, so it skips recognition.
const MIN_TARGET_LINE_CHARS: f64 = 8.0;
/// Average character advance as a fraction of line height in UI text.
const CHAR_ADVANCE_RATIO: f64 = 0.5;
/// Pixels a mask reaches past a match's detected box. The detector's boxes sit
/// a pixel or two inside the laid-out glyphs, and a value's last ink was left
/// clear at three, so the margin is large enough to absorb that shortfall.
const PADDING_PX: i32 = 5;
/// Constant margin every rigid text box keeps on each side of the track's
/// largest detection, in frame pixels. A value's box is measured once per
/// track and then moved rigidly.
///
/// Measured on the scrolling validation clip, the rigid centre sits up to
/// 31.6 px from a value's glyph centre, but that is a detection's own
/// asymmetric padding (a value mask can start near its line's first glyph)
/// and the track's maximum width already spans it: every eligible value is
/// already covered at the minimum margin. Growing the box to that offset would
/// inflate the mask area for no coverage gain, so the margin stays at the
/// minimum three pixels, which only absorbs residual rendering slack.
const MARGIN_PX: f64 = 3.0;
/// A detection this close to a frame edge has a truncated box: the value is
/// cut by the frame there, so its size and centre cannot be trusted.
const EDGE_TOUCH: f64 = 1e-3;
/// A detection smaller than this fraction of the track's largest box in both
/// dimensions is a partial read (one sub-box of a glyph run), not the value's
/// full extent, so it must not position the rigid box.
const MIN_FULL_READ_RATIO: f64 = 0.75;
const THUMB_WIDTH: usize = 64;
const THUMB_HEIGHT: usize = 36;
/// Mean absolute luma difference below which a frame is treated as unchanged.
const CHANGE_THRESHOLD: f64 = 1.5;
const TRACK_IOU: f64 = 0.15;
const MAX_SPANS: usize = 200_000;
/// Samples a track of weak-only matches needs before it becomes a mask.
const MIN_WEAK_DETECTIONS: usize = 2;
/// Longest a text track can go without a match and still be followed: two
/// samples, so a value recognized on alternate samples keeps one track.
const MAX_MISS_SECONDS: f64 = STEP * 2.0;
/// Center-distance match limit, in multiples of the detection's larger side.
const MATCH_DISTANCE_SIDES: f64 = 1.2;
const MIN_SIZE_RATIO: f64 = 0.6;
const MAX_SIZE_RATIO: f64 = 1.6;
/// Cap on a line's cache thumbnail rows. Thumbnails are half the crop's size
/// in each direction, so two boxes around the same text a pixel or two apart
/// still share one scale.
const LINE_KEY_MAX_HEIGHT: u32 = 48;
/// Cap on a thumbnail's columns so a very wide line cannot make a comparison
/// slow.
const LINE_KEY_MAX_WIDTH: u32 = 512;
/// Largest difference in crop width, in frame pixels, between two reads of the
/// same line. The detector's box moves by a pixel or two between samples.
const LINE_MATCH_WIDTH_SLACK: u32 = 4;
/// Largest difference in crop height, in frame pixels.
const LINE_MATCH_HEIGHT_SLACK: u32 = 2;
/// Thumbnail columns and rows tried either way when aligning two thumbnails.
const LINE_MATCH_SHIFT_X: i32 = 2;
const LINE_MATCH_SHIFT_Y: i32 = 1;
/// Side of the square blocks compared, in thumbnail pixels.
const LINE_MATCH_BLOCK: i32 = 4;
/// Largest mean absolute luma difference any one block may show. A changed
/// character changes its blocks far more than resampling and compression do.
const LINE_MATCH_BLOCK_DIFF: u32 = 18;
/// Largest mean absolute luma difference over the whole compared area.
const LINE_MATCH_MEAN_DIFF: u32 = 6;
/// Clear the line cache once it holds this many entries.
const LINE_CACHE_LIMIT: usize = 4096;
/// Extra frame either side of the newly exposed strip read during a scroll,
/// as a fraction of the frame height. A line straddling the strip's edge is
/// then recognized whole instead of clipped, and one that only partly entered
/// on the previous sample gets a second chance on this one.
const STRIP_MARGIN: f64 = 0.06;
/// Longest the scan goes without reading a whole frame, in video seconds. A
/// strip read only sees what just scrolled in, so anything that changed where
/// the page already was is caught within this window.
const FULL_READ_SECONDS: f64 = 0.5;
/// Smallest measured shift worth reusing the previous sample's result for.
/// Below it the page did not really move, and a whole-frame read is cheaper
/// than a margin that large.
const MIN_REUSE_SHIFT: f64 = 0.0015;
/// Slack added to a rect shifted by the measured scroll. The scroll estimate
/// snaps to its own analysis grid, so a shifted match can sit a few pixels off
/// the value; the slack keeps the value's rows inside the mask.
const SHIFT_SLACK: f64 = 0.006;

/// The bundled PP-OCRv6 tiny detector (Apache-2.0; see the asset README).
const DETECTION_MODEL: &[u8] =
    include_bytes!("../../../../assets/text-redaction/PP-OCRv6_det_tiny.onnx");
/// The bundled PP-OCRv6 tiny recognizer (Apache-2.0).
const RECOGNITION_MODEL: &[u8] =
    include_bytes!("../../../../assets/text-redaction/PP-OCRv6_rec_tiny.onnx");
/// Recognizer class labels: one per line, with the CTC blank and a space added
/// when the alphabet is built.
const RECOGNITION_DICT: &str =
    include_str!("../../../../assets/text-redaction/ppocrv6_tiny_dict.txt");

/// One text match on one sample.
#[derive(Clone, Copy)]
struct TextDetection {
    time: f64,
    rect: RedactionRect,
    /// Only weak rules matched it (see `rule_is_weak`).
    weak: bool,
}

/// A match placed on one sample, with whether only weak rules found it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TextMatch {
    rect: RedactionRect,
    weak: bool,
}

/// A private value followed across samples. Its spans are built when the
/// track ends by interpolating between detections, so a scrolling value's
/// cover moves with it instead of freezing on one sample.
struct TextTrack {
    detections: Vec<TextDetection>,
    /// Latest processed sample that was taken and did not detect this value.
    /// A track may be held to the recording's end only when it was not missed
    /// after its last detection; a missed value has left the screen.
    last_miss: Option<f64>,
}

/// A sensitive character run found in one recognized line, in pixels relative
/// to the line's top-left. Storing it relative lets a cached line be re-placed
/// wherever the same text scrolls to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CachedMatch {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    /// The run begins at the line's first non-space character, so its mask
    /// reaches past the line box's left edge.
    starts_line: bool,
    /// The run ends at the line's last non-space character, so its mask
    /// reaches past the line box's right edge.
    ends_line: bool,
    /// Only weak rules matched the run.
    weak: bool,
}

/// Recognition results for one scan, keyed by what each line looks like, so
/// scrolling text that only moved skips recognition. Entries are grouped by
/// crop height so a lookup only compares lines of about the same size.
///
/// Only "nothing private here" is ever reused, and only once two separate
/// reads of the line agreed on it: one misread that garbles a value must not
/// silence that value for every later sighting. A line that was ever read
/// with a match is read again every time, because where a match sits inside a
/// line depends on the exact box it was read in.
#[derive(Default)]
struct LineCache {
    entries: Vec<LineCacheEntry>,
    by_height: HashMap<u32, Vec<usize>>,
}

struct LineCacheEntry {
    thumb: LineThumb,
    /// Whether any read of this line found something private.
    private: bool,
    /// Reads of this line that found nothing private.
    empty_reads: u32,
}

/// Reads that must agree a line holds nothing private before it is reused.
const LINE_REUSE_EMPTY_READS: u32 = 2;
/// Env var that turns line reuse off, so a measurement can compare a scan
/// with and without it.
const NO_LINE_REUSE_ENV: &str = "APEXSHOT_REDACT_NO_LINE_REUSE";

impl LineCache {
    /// The newest cached line that looks like `thumb`.
    fn find(&self, thumb: &LineThumb) -> Option<usize> {
        let low = thumb.crop_height.saturating_sub(LINE_MATCH_HEIGHT_SLACK);
        let high = thumb.crop_height + LINE_MATCH_HEIGHT_SLACK;
        let mut best: Option<usize> = None;
        for height in low..=high {
            let Some(indices) = self.by_height.get(&height) else {
                continue;
            };
            for &index in indices.iter().rev() {
                if best.is_some_and(|best| best >= index) {
                    break;
                }
                if thumbs_match(thumb, &self.entries[index].thumb) {
                    best = Some(index);
                    break;
                }
            }
        }
        best
    }

    /// Whether a line that looks like `thumb` is settled as holding nothing
    /// private, so it can skip recognition.
    fn settled_empty(&self, thumb: &LineThumb) -> bool {
        if std::env::var_os(NO_LINE_REUSE_ENV).is_some() {
            return false;
        }
        self.find(thumb).is_some_and(|index| {
            let entry = &self.entries[index];
            !entry.private && entry.empty_reads >= LINE_REUSE_EMPTY_READS
        })
    }

    /// Record one fresh read of a line.
    fn record(&mut self, thumb: LineThumb, found_private: bool) {
        if let Some(index) = self.find(&thumb) {
            let entry = &mut self.entries[index];
            if found_private {
                entry.private = true;
            } else {
                entry.empty_reads += 1;
            }
            return;
        }
        if self.entries.len() >= LINE_CACHE_LIMIT {
            self.entries.clear();
            self.by_height.clear();
        }
        let index = self.entries.len();
        self.by_height
            .entry(thumb.crop_height)
            .or_default()
            .push(index);
        self.entries.push(LineCacheEntry {
            thumb,
            private: found_private,
            empty_reads: u32::from(!found_private),
        });
    }
}

/// Where the text pass spends its time, reported once when the scan ends.
#[derive(Default, Clone, Copy)]
struct TextTimings {
    /// Reading decoded frames from ffmpeg, which includes ffmpeg's decode.
    decode: f64,
    /// Preparing the frame tensor and running the detection model.
    detection: f64,
    /// Fingerprinting each line for the cache.
    fingerprint: f64,
    /// Running the recognition model on cache misses.
    recognition: f64,
    /// Matching recognized text against the private-value rules.
    matching: f64,
    /// Grouping detections into tracks and retiring expired ones.
    tracking: f64,
    /// Downscaling and dimming frames published to the preview.
    publish: f64,
    /// Detected text lines seen so far.
    lines: usize,
    /// Lines whose recognition was skipped because they were too small to
    /// hold a target.
    skipped: usize,
    /// Lines served from the fingerprint cache.
    cache_hits: usize,
    /// Lines recognized at least once.
    cache_misses: usize,
    /// Lines actually fed to the recognition model (misses minus skipped).
    recognized: usize,
    /// Samples read only as the newly exposed strip, reusing the previous
    /// sample's matches shifted by the measured scroll.
    strip_reads: usize,
}

impl TextTimings {
    /// Fold a worker frame's counters into the scan's totals.
    fn merge(&mut self, frame: TextTimings) {
        self.detection += frame.detection;
        self.fingerprint += frame.fingerprint;
        self.recognition += frame.recognition;
        self.matching += frame.matching;
        self.lines += frame.lines;
        self.skipped += frame.skipped;
        self.cache_hits += frame.cache_hits;
        self.cache_misses += frame.cache_misses;
        self.recognized += frame.recognized;
        self.strip_reads += frame.strip_reads;
    }
}

/// Debug logging of private-text matches, enabled with
/// `APEXSHOT_REDACT_DEBUG=1`.
fn debug_matches() -> bool {
    static DEBUG: OnceLock<bool> = OnceLock::new();
    *DEBUG.get_or_init(|| {
        std::env::var_os("APEXSHOT_REDACT_DEBUG")
            .is_some_and(|value| value != "0" && !value.is_empty())
    })
}

/// Env var naming a file that collects every distinct line the text pass
/// recognized, one per row. Pasting the rows a scan wrongly masked into
/// `corpus/benign.txt` (or missed into `corpus/private.txt`) turns one
/// recording into a lasting test case.
const LINES_FILE_ENV: &str = "APEXSHOT_REDACT_LINES";

/// Append `line` to the lines file once per scan process, if one is set.
fn collect_line(line: &str) {
    static FILE: OnceLock<Option<Mutex<(std::fs::File, HashSet<String>)>>> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os(LINES_FILE_ENV)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        Some(Mutex::new((file, HashSet::new())))
    });
    let Some(file) = file else {
        return;
    };
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    let mut guard = file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (file, seen) = &mut *guard;
    if seen.insert(line.to_owned()) {
        use std::io::Write as _;
        let _ = writeln!(file, "{line}");
    }
}

/// Marks the shared gate's text pass finished when the scan returns, including
/// on an error path, so the face pass never waits on a dead text pass.
struct GateFinish<'a>(Option<&'a ScanGate>);

impl Drop for GateFinish<'_> {
    fn drop(&mut self) {
        if let Some(gate) = self.0 {
            gate.finish_text();
        }
    }
}

/// Scan a recording for private strings and return source-time masks. `text`
/// is never uploaded: OCR runs locally on frames decoded through a pipe.
pub(crate) fn scan_text(
    path: &Path,
    duration: f64,
    cancel: &AtomicBool,
    gate: Option<&ScanGate>,
    motion: Option<&ScrollMotion>,
    publish_frames: bool,
    progress: impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
) -> anyhow::Result<Vec<RedactionMask>> {
    let mut progress = progress;
    let _gate = GateFinish(gate);
    anyhow::ensure!(
        duration.is_finite() && duration > 0.0,
        "text scanning needs a positive finite video duration"
    );
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("text scan cancelled");
    }
    #[cfg(test)]
    FINALIZED_TRACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();

    let metadata = crate::recording::editor::ffmpeg::probe_metadata(path)
        .context("could not read the video dimensions for text scanning")?;
    let (width, height) = scaled_dimensions(metadata.width, metadata.height);
    // Spans are one native source frame each, so the export's half-frame
    // activation always lands on the frame whose rect the span carries. The
    // measured scroll knows the source rate; the metadata rate is the
    // fallback when the scroll pass found no motion to ride.
    let frame_step = motion
        .map(ScrollMotion::frame_step)
        .filter(|step| step.is_finite() && *step > 0.0)
        .unwrap_or_else(|| 1.0 / metadata.export_frame_rate());
    let engine = Arc::new(
        PpOcrEngine::load(text_inference_pools(gate))
            .context("text scanning could not load the bundled text models")?,
    );
    let workers = text_worker_count();
    // `round=up` hands back the frame at or just after each label time. The
    // default rounds to the nearest frame, which returns one about a quarter
    // second past the label; a sample's masks then sit where the value was on
    // the later frame and miss the frame the span claims to cover. The face
    // pass samples at the native rate, where the same convention already lands
    // on the labelled frame, so the two passes share this one exactly.
    let grid = DecodeGrid::new(duration, SAMPLE_RATE, STILL_STRIDE as f64, |n| {
        motion.is_some_and(|m| m.is_moving(n as f64 / SAMPLE_RATE, MOVING_PAD))
    });
    let select = grid.filter();
    let scale = format!(
        "fps={SAMPLE_RATE}:start_time=0:round=up,{select}scale={width}:{height}:flags=bilinear"
    );
    let started = Instant::now();
    let mut timings = TextTimings::default();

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
            .context("could not start ffmpeg for text scanning")?;

    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("ffmpeg stdout pipe was not captured for text scanning");
        }
    };

    let scan = scan_frames(
        &engine,
        workers,
        &mut stdout,
        &grid,
        width,
        height,
        duration,
        frame_step,
        cancel,
        gate,
        motion,
        publish_frames,
        &mut progress,
        &mut timings,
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
        .context("could not wait for ffmpeg after text scanning")?;
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("text scan cancelled");
    }
    anyhow::ensure!(
        status.success(),
        "ffmpeg failed while decoding video for text scanning"
    );
    anyhow::ensure!(
        outcome.frames > 0,
        "ffmpeg decoded no frames for text scanning"
    );
    eprintln!(
        "[apexshot-redact] text pass: {} samples in {:.1}s \
         (decode {:.1}s, detection {:.1}s, fingerprint {:.1}s, recognition {:.1}s, \
         matching {:.1}s, tracking {:.1}s, publish {:.1}s; {} lines, cache {} hits/{} misses, \
         {} skipped, {} recognized, {} strip reads, {workers} workers)",
        outcome.frames,
        started.elapsed().as_secs_f64(),
        timings.decode,
        timings.detection,
        timings.fingerprint,
        timings.recognition,
        timings.matching,
        timings.tracking,
        timings.publish,
        timings.lines,
        timings.cache_hits,
        timings.cache_misses,
        timings.skipped,
        timings.recognized,
        timings.strip_reads,
    );
    Ok(outcome.masks)
}

/// Frames the text pass keeps in flight: up to [`MAX_TEXT_WORKERS`], or the
/// value in [`TEXT_WORKERS_ENV`] for a measurement run.
fn text_worker_count() -> usize {
    let requested = std::env::var(TEXT_WORKERS_ENV)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|count| *count > 0);
    // One frame at a time by default: each inference already spreads across
    // every core, and four frames in flight measured a third slower.
    requested.unwrap_or(1).clamp(1, MAX_TEXT_WORKERS)
}

struct ScanOutcome {
    masks: Vec<RedactionMask>,
    frames: usize,
}

/// How a sample is read when the previous sample's matches can be shifted onto
/// it: the measured frame-to-frame shift and the frame region that needs a
/// fresh detection, in pixels.
#[derive(Clone, Copy)]
struct StripRead {
    shift: (f64, f64),
    region: (u32, u32, u32, u32),
}

/// The previous sample's matches, kept so a strip read can shift them onto the
/// next sample instead of re-recognizing text that only moved.
#[derive(Default)]
struct StripState {
    index: Option<usize>,
    rects: Vec<TextMatch>,
}

/// Plan how each 10 fps sample should be read. When the motion pass measured a
/// confident pure scroll between two consecutive samples, the previous
/// sample's matches can be shifted onto this one and only the newly exposed
/// strip read. A cut or a weak estimate forces a whole-frame read, and so does
/// the [`FULL_READ_SECONDS`] cadence, so content that changes in place is never
/// missed for longer than that.
fn build_strip_plan(
    motion: Option<&ScrollMotion>,
    width: u32,
    height: u32,
    duration: f64,
) -> Vec<Option<StripRead>> {
    let samples = (duration * SAMPLE_RATE).ceil() as usize + 2;
    let mut plan = vec![None; samples];
    let Some(motion) = motion else {
        return plan;
    };
    let full_read_every = (FULL_READ_SECONDS * SAMPLE_RATE).round().max(1.0) as usize;
    let mut last_full = 0usize;
    for index in 1..samples {
        if index - last_full >= full_read_every {
            last_full = index;
            continue;
        }
        let from = (index - 1) as f64 / SAMPLE_RATE;
        let to = index as f64 / SAMPLE_RATE;
        let Some(shift) = motion.displacement(from, to) else {
            last_full = index;
            continue;
        };
        if shift.0.abs().max(shift.1.abs()) < MIN_REUSE_SHIFT {
            last_full = index;
            continue;
        }
        let (dx, dy) = (shift.0 * f64::from(width), shift.1 * f64::from(height));
        let margin = (STRIP_MARGIN * f64::from(height)).max(1.0);
        let (mut left, mut top, mut right, mut bottom) =
            (0.0_f64, 0.0_f64, f64::from(width), f64::from(height));
        if dx.abs() >= 0.5 && dy.abs() >= 0.5 {
            // Moving on both axes leaves no narrow strip to read.
            last_full = index;
            continue;
        } else if dy.abs() >= 0.5 {
            // Read one more sample's worth on the old-content side. A line
            // caught in the exposed band is then still inside the next
            // sample's crop, so a clipped or garbled first read gets a clean
            // second one instead of leaving only a fragment behind.
            if dy > 0.0 {
                bottom = 2.0 * dy;
            } else {
                top = f64::from(height) + 2.0 * dy;
            }
        } else if dx.abs() >= 0.5 {
            if dx > 0.0 {
                right = 2.0 * dx;
            } else {
                left = f64::from(width) + 2.0 * dx;
            }
        } else {
            last_full = index;
            continue;
        }
        top = (top - margin).max(0.0);
        bottom = (bottom + margin).min(f64::from(height));
        left = (left - margin).max(0.0);
        right = (right + margin).min(f64::from(width));
        if right - left < 1.0 || bottom - top < 1.0 {
            last_full = index;
            continue;
        }
        plan[index] = Some(StripRead {
            shift,
            region: (left as u32, top as u32, right as u32, bottom as u32),
        });
    }
    plan
}

/// The previous sample's result when it can be shifted onto `index`. Only the
/// immediate previous sample is valid: a skipped sample has no result at all.
fn shiftable_previous(
    index: usize,
    plan: &[Option<StripRead>],
    state: &Mutex<StripState>,
) -> Option<(StripRead, Vec<TextMatch>)> {
    let strip = (*plan.get(index)?)?;
    let previous = index.checked_sub(1)?;
    let state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (state.index == Some(previous)).then(|| (strip, state.rects.clone()))
}

/// Remember this sample's matches for the next strip read. Out-of-order worker
/// results never replace a newer sample.
fn store_strip_result(state: &Mutex<StripState>, index: usize, rects: &[TextMatch]) {
    let mut state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.index.map_or(true, |last| index > last) {
        state.index = Some(index);
        state.rects = rects.to_vec();
    }
}

/// One sampled frame's recognition output, produced on a worker thread.
struct FrameResult {
    rects: Vec<TextMatch>,
    timings: TextTimings,
    /// Whether the sample reused the previous sample's matches shifted by the
    /// measured scroll and read only the newly exposed strip.
    reused: bool,
}

/// A decoded sample waiting for its recognition result and its turn to be
/// tracked, so samples are always consumed in order.
struct PendingSample {
    index: usize,
    time: f64,
    rgb: Vec<u8>,
    /// Whether the frame was submitted for recognition.
    submitted: bool,
}

/// A small pool that runs detection and recognition for whole frames. Frames
/// are independent, so two to four of them overlap the detector of one sample
/// with the recognizer of another; results are matched back to their sample
/// index before tracking.
struct TextPool {
    jobs: Option<SyncSender<(usize, Vec<u8>)>>,
    results: Receiver<(usize, anyhow::Result<FrameResult>)>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl TextPool {
    fn new(
        engine: Arc<PpOcrEngine>,
        workers: usize,
        width: u32,
        height: u32,
        plan: Arc<Vec<Option<StripRead>>>,
    ) -> Self {
        let (job_tx, job_rx) = mpsc::sync_channel::<(usize, Vec<u8>)>(workers.max(1));
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (result_tx, results) = mpsc::channel();
        // One cache shared by every worker: frames read out of order can still
        // reuse a line another worker already paid for. Two frames may miss
        // the same line concurrently and pay twice, which only costs time.
        let cache = Arc::new(Mutex::new(LineCache::default()));
        let strip_state = Arc::new(Mutex::new(StripState::default()));
        let mut handles = Vec::with_capacity(workers.max(1));
        for _ in 0..workers.max(1) {
            let engine = engine.clone();
            let job_rx = job_rx.clone();
            let result_tx = result_tx.clone();
            let cache = cache.clone();
            let plan = plan.clone();
            let strip_state = strip_state.clone();
            handles.push(std::thread::spawn(move || {
                super::priority::lower_current_thread();
                loop {
                    let job = {
                        let receiver = job_rx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        receiver.recv()
                    };
                    let Ok((index, rgb)) = job else { break };
                    let mut timings = TextTimings::default();
                    let time = index as f64 / SAMPLE_RATE;
                    let reuse = shiftable_previous(index, &plan, &strip_state);
                    let reused = reuse.is_some();
                    let result = recognize_private(
                        &engine,
                        &rgb,
                        width,
                        height,
                        time,
                        &cache,
                        &mut timings,
                        reuse
                            .as_ref()
                            .map(|(strip, previous)| (strip, previous.as_slice())),
                    )
                    .map(|(rects, remembered)| {
                        store_strip_result(&strip_state, index, &remembered);
                        FrameResult {
                            rects,
                            timings,
                            reused,
                        }
                    });
                    if result_tx.send((index, result)).is_err() {
                        break;
                    }
                }
            }));
        }
        drop(result_tx);
        Self {
            jobs: Some(job_tx),
            results,
            workers: handles,
        }
    }

    fn submit(&self, index: usize, rgb: Vec<u8>) -> anyhow::Result<()> {
        self.jobs
            .as_ref()
            .context("text scan workers are not running")?
            .send((index, rgb))
            .context("text scan workers stopped unexpectedly")
    }

    /// Store every result that has already arrived.
    fn collect(&self, completed: &mut HashMap<usize, FrameResult>) -> anyhow::Result<()> {
        loop {
            match self.results.try_recv() {
                Ok((index, result)) => {
                    completed.insert(index, result?);
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    /// Wait for the next result, whichever sample it belongs to.
    fn receive(&self, completed: &mut HashMap<usize, FrameResult>) -> anyhow::Result<()> {
        match self.results.recv() {
            Ok((index, result)) => {
                completed.insert(index, result?);
                Ok(())
            }
            Err(_) => anyhow::bail!("text scan workers stopped before reporting every sample"),
        }
    }
}

impl Drop for TextPool {
    fn drop(&mut self) {
        // Close the job channel, then drop the result receiver so a worker
        // blocked on sending a result wakes up and exits before the join.
        self.jobs = None;
        let (_, closed) = mpsc::channel();
        drop(std::mem::replace(&mut self.results, closed));
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Track, report and mask samples in their decoded order while the pool works
/// ahead. Everything the scan accumulates lives here so processing one sample
/// is a single ordered step.
struct TextScanState<'a> {
    width: u32,
    height: u32,
    duration: f64,
    cancel: &'a AtomicBool,
    gate: Option<&'a ScanGate>,
    motion: Option<&'a ScrollMotion>,
    publish_frames: bool,
    tracks: Vec<TextTrack>,
    /// Tracks that expired during the scan but are held back until the end so
    /// two tracks for the same value can still be recognized and merged before
    /// either becomes a mask.
    pending_tracks: Vec<TextTrack>,
    masks: Vec<RedactionMask>,
    span_count: usize,
    last_matches: Vec<TextMatch>,
    retired_tracks: usize,
    timings: TextTimings,
}

impl TextScanState<'_> {
    fn process(
        &mut self,
        sample: PendingSample,
        result: Option<FrameResult>,
        progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
    ) -> anyhow::Result<()> {
        let t = sample.time;
        // Tracks that can no longer be matched are complete; finish them
        // before matching this sample's values.
        let tracking_started = Instant::now();
        self.retired_tracks +=
            finalize_expired_tracks(&mut self.tracks, t, &mut self.pending_tracks);
        self.timings.tracking += tracking_started.elapsed().as_secs_f64();

        // Only genuinely new values become live hits. Unchanged frames reuse
        // the previous matches for masking, and a re-read frame repeats values
        // that were already reported; emitting those again would make the
        // panel's discovery animation tick once per sample for the same text.
        let mut fresh: Vec<TextMatch> = Vec::new();
        if sample.submitted {
            let result = result.expect("a submitted sample has a recognition result");
            let mut timings = result.timings;
            if result.reused {
                timings.strip_reads = 1;
            }
            self.timings.merge(timings);
            let previous = &self.last_matches;
            fresh = result
                .rects
                .iter()
                .filter(|found| {
                    !previous
                        .iter()
                        .any(|earlier| iou(earlier.rect, found.rect) >= TRACK_IOU)
                })
                .copied()
                .collect();
            self.last_matches = result.rects;
            if self.cancel.load(Ordering::Relaxed) {
                anyhow::bail!("text scan cancelled");
            }
        }

        let hits: Vec<ScanHit> = fresh
            .iter()
            .map(|found| ScanHit {
                time: t,
                kind: RedactionKind::Text,
                rect: found.rect,
            })
            .collect();
        // Everything visible on this sample, not just the newly discovered
        // values: the face pass draws these on the frame it publishes.
        let mut boxes: Vec<(RedactionKind, RedactionRect)> = self
            .last_matches
            .iter()
            .map(|found| (RedactionKind::Text, found.rect))
            .collect();
        let tracking_started = Instant::now();
        update_tracks(&mut self.tracks, &self.last_matches, t, self.motion);
        self.timings.tracking += tracking_started.elapsed().as_secs_f64();
        // Distinct matched values, not detections: a value followed across
        // samples counts once, including tracks that have already ended.
        let counts = ScanCounts {
            faces: self.gate.map_or(0, ScanGate::face_count),
            texts: self.retired_tracks + self.tracks.len(),
        };
        if let Some(gate) = self.gate {
            let sampled: Vec<ScanHit> = boxes
                .iter()
                .map(|(kind, rect)| ScanHit {
                    time: t,
                    kind: *kind,
                    rect: *rect,
                })
                .collect();
            gate.text_sampled(t, &sampled, counts.texts);
        }
        // In a combined scan the face pass usually runs ahead, and then this
        // pass, the one further behind, shows its frame with the face boxes
        // found near it.
        let publishes = self.publish_frames || self.gate.is_some_and(|gate| gate.text_publishes(t));
        let frame = if publishes {
            let publish_started = Instant::now();
            if let Some(gate) = self.gate {
                boxes.extend(
                    gate.face_hits_near(t, self.motion)
                        .into_iter()
                        .map(|hit| (hit.kind, hit.rect)),
                );
            }
            let frame = build_scan_frame(&sample.rgb, self.width, self.height, t, boxes, counts);
            self.timings.publish += publish_started.elapsed().as_secs_f64();
            frame
        } else {
            None
        };
        progress((t / self.duration).clamp(0., 1.), &hits, frame);
        Ok(())
    }
}

fn scan_frames(
    engine: &Arc<PpOcrEngine>,
    workers: usize,
    stdout: &mut ChildStdout,
    grid: &DecodeGrid,
    width: u32,
    height: u32,
    duration: f64,
    frame_step: f64,
    cancel: &AtomicBool,
    gate: Option<&ScanGate>,
    motion: Option<&ScrollMotion>,
    publish_frames: bool,
    progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
    timings: &mut TextTimings,
) -> anyhow::Result<ScanOutcome> {
    let frame_len = width as usize * height as usize * 3;
    let plan = Arc::new(build_strip_plan(motion, width, height, duration));
    let pool = TextPool::new(engine.clone(), workers, width, height, plan);
    let mut state = TextScanState {
        width,
        height,
        duration,
        cancel,
        gate,
        motion,
        publish_frames,
        tracks: Vec::new(),
        pending_tracks: Vec::new(),
        masks: Vec::new(),
        span_count: 0,
        last_matches: Vec::new(),
        retired_tracks: 0,
        timings: TextTimings::default(),
    };
    let mut pending: VecDeque<PendingSample> = VecDeque::new();
    let mut completed: HashMap<usize, FrameResult> = HashMap::new();
    let mut last_changed_thumbnail: Option<Vec<u8>> = None;
    let mut last_submitted: Option<f64> = None;
    let mut frames = 0usize;

    for sample in grid.indices() {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("text scan cancelled");
        }
        // The face pass running out means its half of the cores is free; the
        // rest of the text work takes the whole CPU.
        engine.set_whole_cpu(gate.is_some_and(ScanGate::face_finished));
        let mut rgb = vec![0u8; frame_len];
        let read_started = Instant::now();
        let read = read_frame(stdout, &mut rgb, cancel);
        state.timings.decode += read_started.elapsed().as_secs_f64();
        match read? {
            FrameRead::EndBeforeFrame => break,
            FrameRead::Frame => {}
        }
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("text scan cancelled");
        }
        let t = sample as f64 / SAMPLE_RATE;
        if t >= duration {
            // Decode to the end so ffmpeg finishes normally, but never create
            // a span past the recording's duration.
            drain_ready(
                &mut state,
                &mut pending,
                &mut completed,
                &pool,
                progress,
                false,
            )?;
            continue;
        }
        // Skip decoded frames the page did not move across: recognizing them
        // would repeat a still page four times over. Anything near a measured
        // scroll is processed, so a value is tracked frame by frame while it
        // moves instead of being interpolated over half a second.
        let moving = motion.is_some_and(|motion| motion.is_moving(t, MOVING_PAD));
        if !moving && sample % STILL_STRIDE != 0 {
            continue;
        }
        frames += 1;
        let fingerprint_started = Instant::now();
        let thumbnail = thumbnail(&rgb, width, height);
        let changed = last_changed_thumbnail
            .as_ref()
            .map(|previous| mean_abs_diff(previous, &thumbnail) >= CHANGE_THRESHOLD)
            .unwrap_or(true);
        // A 64x36 thumbnail of light text on a flat page barely flinches while
        // the page scrolls, so the luma test alone submits only the first
        // sample and every value after it goes unrecognized. Measured motion
        // since the last submitted sample also warrants recognition, whether
        // the interval ends displaced or merely passed through a moving step.
        let moved = motion.is_some_and(|motion| {
            last_submitted.is_some_and(|previous| {
                motion.has_scroll(previous, t) || {
                    let (dx, dy) = motion.max_step_shift(previous, t);
                    dx > 0.0 || dy > 0.0
                }
            })
        });
        let submit = changed || moved;
        state.timings.fingerprint += fingerprint_started.elapsed().as_secs_f64();
        if submit {
            last_changed_thumbnail = Some(thumbnail);
            last_submitted = Some(t);
            pool.submit(sample, rgb.clone())?;
        }
        pending.push_back(PendingSample {
            index: sample,
            time: t,
            rgb,
            submitted: submit,
        });
        // Bound the frames held in memory. While the oldest sample is still
        // being recognized, the main thread waits here and lets every worker
        // run; the next decode starts as soon as the queue drains.
        let blocking = pending.len() > workers.max(1);
        drain_ready(
            &mut state,
            &mut pending,
            &mut completed,
            &pool,
            progress,
            blocking,
        )?;
    }

    while !pending.is_empty() {
        drain_ready(
            &mut state,
            &mut pending,
            &mut completed,
            &pool,
            progress,
            true,
        )?;
    }

    finalize_all_tracks(
        &mut state.pending_tracks,
        &mut state.tracks,
        duration,
        motion,
        frame_step,
        width,
        height,
        &mut state.masks,
        &mut state.span_count,
    )?;
    let kept_masks = drop_redundant_text_masks(&mut state.masks);
    #[cfg(test)]
    {
        // Keep the test-only track dump aligned with the surviving masks.
        let mut dump = FINALIZED_TRACKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut kept_tracks = Vec::with_capacity(kept_masks.len());
        for &index in &kept_masks {
            if let Some(track) = dump.get(index) {
                kept_tracks.push(track.clone());
            }
        }
        *dump = kept_tracks;
    }
    #[cfg(not(test))]
    let _ = kept_masks;
    *timings = state.timings;

    Ok(ScanOutcome {
        masks: state.masks,
        frames,
    })
}

/// Process queued samples in order. A sample that needed no recognition is
/// ready immediately; a submitted one waits for the pool. `blocking` lets the
/// caller wait for the front sample's result instead of returning.
fn drain_ready(
    state: &mut TextScanState<'_>,
    pending: &mut VecDeque<PendingSample>,
    completed: &mut HashMap<usize, FrameResult>,
    pool: &TextPool,
    progress: &mut impl FnMut(f64, &[ScanHit], Option<ScanFrame>),
    blocking: bool,
) -> anyhow::Result<()> {
    loop {
        pool.collect(completed)?;
        while let Some(front) = pending.front() {
            if front.submitted && !completed.contains_key(&front.index) {
                break;
            }
            let sample = pending.pop_front().expect("front sample exists");
            let result = completed.remove(&sample.index);
            state.process(sample, result, progress)?;
        }
        if !blocking || pending.is_empty() {
            return Ok(());
        }
        let front_needs_result = pending
            .front()
            .is_some_and(|front| front.submitted && !completed.contains_key(&front.index));
        if front_needs_result {
            pool.receive(completed)?;
        } else {
            return Ok(());
        }
    }
}

/// One recognized line. Character boxes are relative to the line's top-left,
/// in frame pixels, so a cached line can be re-placed anywhere it scrolls to.
struct RecognizedLine {
    text: String,
    chars: Vec<CharBox>,
}

impl Default for RecognizedLine {
    fn default() -> Self {
        Self {
            text: String::new(),
            chars: Vec::new(),
        }
    }
}

/// Pixel box of one recognized character, relative to its line's top-left.
#[derive(Clone, Copy)]
struct CharBox {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// The bundled PP-OCRv6 tiny reader: fully convolutional detection followed by
/// a CTC recognizer over 48-pixel-high line crops.
struct PpOcrEngine {
    detection: rten::Model,
    recognition: rten::Model,
    /// CTC blank, one label per dictionary line, then a space.
    chars: Vec<String>,
    /// Where inference runs. The default is the model library's global pool;
    /// a combined scan overrides it with the text pass's own bounded pool.
    run_options: rten::RunOptions,
    /// Pool used once the face pass has finished and the whole CPU is free.
    full_run_options: rten::RunOptions,
    /// Whether inference should use the whole-CPU pool.
    whole_cpu: AtomicBool,
}

/// The text pass's inference pools for a combined scan: the half of the cores
/// the face pass does not take, and one sized for the whole CPU once the face
/// pass is done. A lone text pass keeps the default pool.
fn text_inference_pools(
    gate: Option<&ScanGate>,
) -> Option<(Arc<rten::ThreadPool>, Arc<rten::ThreadPool>)> {
    gate.map(|_| {
        let cores = scan_core_count();
        let threads = (cores / 2).max(1);
        eprintln!(
            "[apexshot-redact] text pass: {threads} inference threads ({cores} once the face pass is done)"
        );
        let pools = (
            Arc::new(rten::ThreadPool::with_num_threads(threads)),
            Arc::new(rten::ThreadPool::with_num_threads(cores.max(1))),
        );
        super::priority::lower_pool(&pools.0);
        super::priority::lower_pool(&pools.1);
        pools
    })
}

impl PpOcrEngine {
    /// Load the bundled models and dictionary. Nothing is downloaded: the
    /// files are compiled into the binary and loaded from static slices.
    fn load(pools: Option<(Arc<rten::ThreadPool>, Arc<rten::ThreadPool>)>) -> anyhow::Result<Self> {
        let detection = rten::Model::load_static_slice(DETECTION_MODEL)
            .context("could not load the bundled text detection model")?;
        let recognition = rten::ModelOptions::with_all_ops()
            .prepack_weights(true)
            .load_static_slice(RECOGNITION_MODEL)
            .context("could not load the bundled text recognition model")?;
        let mut chars = vec![String::new()];
        chars.extend(RECOGNITION_DICT.lines().map(str::to_string));
        chars.push(" ".to_string());
        let (pool, full_pool) = pools.unzip();
        let run_options = rten::RunOptions::default().with_thread_pool(pool);
        let full_run_options = rten::RunOptions::default().with_thread_pool(full_pool);
        Ok(Self {
            detection,
            recognition,
            chars,
            run_options,
            full_run_options,
            whole_cpu: AtomicBool::new(false),
        })
    }

    /// Switch inference to the whole-CPU pool once the face pass is done.
    fn set_whole_cpu(&self, whole_cpu: bool) {
        self.whole_cpu.store(whole_cpu, Ordering::Relaxed);
    }

    /// The pool the next inference runs on.
    fn options(&self) -> rten::RunOptions {
        if self.whole_cpu.load(Ordering::Relaxed) {
            self.full_run_options.clone()
        } else {
            self.run_options.clone()
        }
    }

    /// Detect text-line boxes on the frame, in frame pixels.
    fn detect(
        &self,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> anyhow::Result<Vec<(i32, i32, i32, i32)>> {
        let side = DETECT_SIDE as f32;
        let scale = (side / width.max(height) as f32).min(1.0);
        let new_width = ((width as f32 * scale).round() as usize)
            .max(DETECT_GRID)
            .div_ceil(DETECT_GRID)
            * DETECT_GRID;
        let new_height = ((height as f32 * scale).round() as usize)
            .max(DETECT_GRID)
            .div_ceil(DETECT_GRID)
            * DETECT_GRID;
        let image = RgbImage::from_raw(width, height, rgb.to_vec())
            .context("could not build a frame for text detection")?;
        let resized = image::imageops::resize(
            &image,
            new_width as u32,
            new_height as u32,
            FilterType::Triangle,
        );
        let mut input = vec![0f32; 3 * new_height * new_width];
        for y in 0..new_height {
            for x in 0..new_width {
                let pixel = resized.get_pixel(x as u32, y as u32).0;
                for channel in 0..3 {
                    input[channel * new_height * new_width + y * new_width + x] =
                        (pixel[channel] as f32 / 255.0 - DETECT_MEAN[channel])
                            / DETECT_STD[channel];
                }
            }
        }
        let tensor = Tensor::from_data(&[1usize, 3, new_height, new_width], input);
        let output = self
            .detection
            .run_one(tensor.into(), Some(self.options()))
            .context("text detection model failed")?;
        let output: Tensor = output
            .try_into()
            .context("unexpected text detection output tensor")?;
        let shape = output.shape().to_vec();
        let (output_height, output_width) = match shape.as_slice() {
            [1, 1, height, width] => (*height, *width),
            [1, height, width] => (*height, *width),
            other => anyhow::bail!("unexpected text detection output shape {other:?}"),
        };
        Ok(detection_boxes(
            &output,
            output_width,
            output_height,
            width,
            height,
        ))
    }

    /// Join boxes that sit on the same baseline into line boxes.
    fn merge_lines(boxes: Vec<(i32, i32, i32, i32)>) -> Vec<(i32, i32, i32, i32)> {
        let mut boxes = boxes;
        boxes.sort_by_key(|bounds| (bounds.1 + bounds.3) / 2);
        let mut used = vec![false; boxes.len()];
        let mut lines = Vec::new();
        for start in 0..boxes.len() {
            if used[start] {
                continue;
            }
            used[start] = true;
            let mut current = boxes[start];
            loop {
                let mut merged = false;
                for other in 0..boxes.len() {
                    if used[other] {
                        continue;
                    }
                    let next = boxes[other];
                    let overlap = (current.3.min(next.3) - current.1.max(next.1)).max(0);
                    let smaller_height = (current.3 - current.1).min(next.3 - next.1).max(1);
                    let gap = (current.0.max(next.0) - current.2.min(next.2)).max(0);
                    let taller = (current.3 - current.1).max(next.3 - next.1).max(1);
                    if overlap * 2 >= smaller_height && gap <= (taller * 6) / 5 {
                        current = (
                            current.0.min(next.0),
                            current.1.min(next.1),
                            current.2.max(next.2),
                            current.3.max(next.3),
                        );
                        used[other] = true;
                        merged = true;
                    }
                }
                if !merged {
                    break;
                }
            }
            lines.push(current);
        }
        lines.sort_by_key(|bounds| (bounds.1, bounds.0));
        lines
    }

    /// Recognize line crops in width-sorted batches, returning one result per
    /// input box in input order.
    fn recognize(
        &self,
        rgb: &[u8],
        width: u32,
        height: u32,
        boxes: &[(i32, i32, i32, i32)],
        max_width: usize,
    ) -> anyhow::Result<Vec<RecognizedLine>> {
        struct Crop {
            index: usize,
            box_width: usize,
            box_height: usize,
            width: usize,
            data: Vec<f32>,
        }

        let frame_width = (width as usize).max(1);
        let frame_height = (height as usize).max(1);
        let mut prepared: Vec<Crop> = Vec::with_capacity(boxes.len());
        for (index, &(left, top, right, bottom)) in boxes.iter().enumerate() {
            let box_width = (right - left).max(0) as usize;
            let box_height = (bottom - top).max(0) as usize;
            let Some((out_height, out_width)) =
                recognition_crop_size(box_width, box_height, max_width)
            else {
                continue;
            };
            let left = left.max(0) as usize;
            let top = top.max(0) as usize;
            let mut data = vec![0f32; out_height * out_width];
            for y in 0..out_height {
                let source_y = (top + y * box_height / out_height).min(frame_height - 1);
                for x in 0..out_width {
                    let source_x = (left + x * box_width / out_width).min(frame_width - 1);
                    let pixel = (source_y * frame_width + source_x) * 3;
                    let luma = (u32::from(rgb[pixel]) * 77
                        + u32::from(rgb[pixel + 1]) * 150
                        + u32::from(rgb[pixel + 2]) * 29)
                        >> 8;
                    data[y * out_width + x] = (luma as f32 / 255.0 - 0.5) / 0.5;
                }
            }
            prepared.push(Crop {
                index,
                box_width,
                box_height,
                width: out_width,
                data,
            });
        }
        prepared.sort_by_key(|crop| crop.width);

        let mut lines: Vec<RecognizedLine> = (0..boxes.len())
            .map(|_| RecognizedLine::default())
            .collect();
        for range in bucket_batches(&prepared, |crop| crop.width, REC_BATCH) {
            let group = &prepared[range];
            let max_width = padded_recognition_width(group[0].width);
            let mut input = vec![0f32; group.len() * 3 * REC_HEIGHT * max_width];
            for (batch, crop) in group.iter().enumerate() {
                let plane = REC_HEIGHT * max_width;
                let start = batch * 3 * plane;
                for (y, row) in crop.data.chunks_exact(crop.width).enumerate() {
                    let offset = start + y * max_width;
                    input[offset..offset + crop.width].copy_from_slice(row);
                }
                // Recognition uses the same normalized luma on all three channels.
                input.copy_within(start..start + plane, start + plane);
                input.copy_within(start..start + plane, start + 2 * plane);
            }
            let tensor = Tensor::from_data(&[group.len(), 3, REC_HEIGHT, max_width], input);
            let output = self
                .recognition
                .run_one(tensor.into(), Some(self.options()))
                .context("text recognition model failed")?;
            let output: Tensor = output
                .try_into()
                .context("unexpected text recognition output tensor")?;
            let shape = output.shape().to_vec();
            let (timesteps, classes) = match shape.as_slice() {
                [batch, timesteps, classes] if *batch == group.len() => (*timesteps, *classes),
                other => anyhow::bail!("unexpected text recognition output shape {other:?}"),
            };
            for (batch, crop) in group.iter().enumerate() {
                lines[crop.index] = ctc_decode(
                    &output,
                    batch,
                    timesteps,
                    classes,
                    &self.chars,
                    crop.width as f64 / max_width as f64,
                    crop.box_width,
                    crop.box_height,
                );
            }
        }
        Ok(lines)
    }
}

/// Threshold a detector probability map and turn its contours into frame-pixel
/// boxes, grown by [`DETECT_EXPAND_PX`] and scaled by the frame/map ratio.
fn detection_boxes(
    output: &Tensor,
    output_width: usize,
    output_height: usize,
    frame_width: u32,
    frame_height: u32,
) -> Vec<(i32, i32, i32, i32)> {
    // Both accepted output ranks hold a single probability plane.
    let mask = NdTensor::<bool, 2>::from_data(
        [output_height, output_width],
        output
            .to_contiguous()
            .data()
            .iter()
            .map(|&p| p > DETECT_THRESHOLD)
            .collect::<Vec<_>>(),
    );
    let contours = find_contours(mask.view(), RetrievalMode::External);
    let scale_x = frame_width as f32 / output_width as f32;
    let scale_y = frame_height as f32 / output_height as f32;
    let mut boxes = Vec::new();
    for polygon in contours.iter() {
        let points: Vec<_> = polygon.iter().map(|point| point.to_f32()).collect();
        let simplified = simplify_polygon(&points, 2.0);
        let Some(mut rect) = min_area_rect(&simplified) else {
            continue;
        };
        rect.resize(
            rect.width() + DETECT_EXPAND_PX,
            rect.height() + DETECT_EXPAND_PX,
        );
        let bounds = rect.bounding_rect();
        let left = ((bounds.left() * scale_x) as i32).max(0);
        let top = ((bounds.top() * scale_y) as i32).max(0);
        let right = ((bounds.right() * scale_x) as i32).min(frame_width as i32);
        let bottom = ((bounds.bottom() * scale_y) as i32).min(frame_height as i32);
        if right - left > DETECT_MIN_WIDTH && bottom - top > DETECT_MIN_HEIGHT {
            boxes.push((left, top, right, bottom));
        }
    }
    boxes
}

/// Size of a line's recognition crop: [`REC_HEIGHT`] high, the width that
/// keeps its aspect, capped at `max_width`. `None` for a degenerate box.
fn recognition_crop_size(
    box_width: usize,
    box_height: usize,
    max_width: usize,
) -> Option<(usize, usize)> {
    if box_width < 4 || box_height < 4 {
        return None;
    }
    let width = ((REC_HEIGHT as f32 * box_width as f32 / box_height as f32).round() as usize)
        .clamp(8, max_width.max(8));
    Some((REC_HEIGHT, width))
}

/// The width a recognition crop is padded to: its own width rounded up to
/// [`REC_WIDTH_BUCKET`].
fn padded_recognition_width(width: usize) -> usize {
    width.max(1).div_ceil(REC_WIDTH_BUCKET) * REC_WIDTH_BUCKET
}

/// Split crops sorted by width into batches of at most `batch` that share one
/// padded width, so every crop in a batch is padded the same way it would be
/// alone.
fn bucket_batches<T>(sorted: &[T], width: impl Fn(&T) -> usize, batch: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < sorted.len() {
        let bucket = padded_recognition_width(width(&sorted[start]));
        let mut end = start + 1;
        while end < sorted.len() && padded_recognition_width(width(&sorted[end])) == bucket {
            end += 1;
        }
        for range in batch_ranges(end - start, batch) {
            ranges.push(start + range.start..start + range.end);
        }
        start = end;
    }
    ranges
}

/// Split `count` sorted crops into batches of at most `batch`.
fn batch_ranges(count: usize, batch: usize) -> Vec<Range<usize>> {
    let batch = batch.max(1);
    (0..count)
        .step_by(batch)
        .map(|start| start..(start + batch).min(count))
        .collect()
}

/// CTC greedy decode of one batch item: collapse repeats, drop blanks, and
/// keep each emitted character's timestep run so it maps back to pixels.
fn ctc_decode(
    output: &Tensor,
    batch: usize,
    timesteps: usize,
    classes: usize,
    chars: &[String],
    content_fraction: f64,
    box_width: usize,
    box_height: usize,
) -> RecognizedLine {
    let mut line = RecognizedLine::default();
    if timesteps == 0 || classes == 0 || box_width == 0 || box_height == 0 {
        return line;
    }
    // The line fills only `content_fraction` of the padded input, so only that
    // share of the timesteps maps onto the line's own pixels.
    let content_steps = (timesteps as f64 * content_fraction.clamp(1e-6, 1.0)).max(1e-6);
    // Avoid a dynamic-rank tensor lookup for every character in the
    // dictionary at every time step. Contiguous model output is borrowed.
    let scores = output.to_contiguous();
    let start = batch * timesteps * classes;
    let scores = &scores.data()[start..start + timesteps * classes];
    let mut previous = usize::MAX;
    let mut run_start = 0usize;
    for step in 0..=timesteps {
        let class = if step == timesteps {
            usize::MAX
        } else {
            let mut best = 0usize;
            let mut best_score = f32::NEG_INFINITY;
            let row = &scores[step * classes..(step + 1) * classes];
            for (candidate, &score) in row.iter().enumerate() {
                if score > best_score {
                    best_score = score;
                    best = candidate;
                }
            }
            best
        };
        if class != previous {
            if previous != usize::MAX && previous != 0 {
                if let Some(label) = chars.get(previous) {
                    let left = ((run_start as f64 / content_steps) * box_width as f64)
                        .round()
                        .min(box_width as f64 - 1.0) as i32;
                    let right = ((step as f64 / content_steps) * box_width as f64).round() as i32;
                    let right = right.max(left + 1).min(box_width as i32);
                    for _ in label.chars() {
                        line.chars.push(CharBox {
                            left,
                            top: 0,
                            right,
                            bottom: box_height as i32,
                        });
                    }
                    line.text.push_str(label);
                }
            }
            run_start = step;
            previous = class;
        }
    }
    line
}

fn recognize_private(
    engine: &PpOcrEngine,
    rgb: &[u8],
    width: u32,
    height: u32,
    time: f64,
    cache: &Mutex<LineCache>,
    timings: &mut TextTimings,
    reuse: Option<(&StripRead, &[TextMatch])>,
) -> anyhow::Result<(Vec<TextMatch>, Vec<TextMatch>)> {
    let detection_started = Instant::now();
    let detected = match reuse {
        Some((strip, _)) => {
            // Read only the frame region the scroll exposed. The detector sees
            // the same pixel scale as it would on the whole frame whenever the
            // strip is full width, so a line is found exactly where it was.
            let (left, top, right, bottom) = strip.region;
            let row_bytes = width as usize * 3;
            let left = (left as usize).min(width as usize);
            let right = (right as usize).min(width as usize);
            let mut top = (top as usize).min(height as usize);
            let mut bottom = (bottom as usize).min(height as usize);
            // The detector rounds its input to a fixed grid. Growing the crop
            // until that rounded height matches the whole frame's scale keeps
            // a short band from being stretched, which garbles long values.
            let full_scale = (DETECT_SIDE as f64 / f64::from(width.max(height))).min(1.0);
            if full_scale < 1.0 && bottom > top {
                let rows = bottom - top;
                let wanted = ((rows as f64 * full_scale).round().max(1.0) as usize)
                    .div_ceil(DETECT_GRID)
                    * DETECT_GRID;
                let needed = ((wanted as f64 / full_scale).round() as usize).max(rows);
                let grown_bottom = (bottom + needed - rows).min(height as usize);
                bottom = grown_bottom;
                if grown_bottom - top < needed {
                    top = bottom.saturating_sub(needed);
                }
            }
            let sub_width = right.saturating_sub(left);
            let sub_height = bottom.saturating_sub(top);
            anyhow::ensure!(
                sub_width > 0 && sub_height > 0,
                "the text strip read lies outside the frame"
            );
            let sub_rgb = if left == 0 && right == width as usize {
                std::borrow::Cow::Borrowed(&rgb[top * row_bytes..bottom * row_bytes])
            } else {
                let mut buffer = Vec::with_capacity(sub_width * sub_height * 3);
                for row in top..bottom {
                    let start = row * row_bytes + left * 3;
                    buffer.extend_from_slice(&rgb[start..start + sub_width * 3]);
                }
                std::borrow::Cow::Owned(buffer)
            };
            engine
                .detect(sub_rgb.as_ref(), sub_width as u32, sub_height as u32)
                .context("text detection failed while scanning")?
                .into_iter()
                .map(|(box_left, box_top, box_right, box_bottom)| {
                    (
                        box_left + left as i32,
                        box_top + top as i32,
                        box_right + left as i32,
                        box_bottom + top as i32,
                    )
                })
                .collect()
        }
        None => engine
            .detect(rgb, width, height)
            .context("text detection failed while scanning")?,
    };
    let lines = PpOcrEngine::merge_lines(detected);
    timings.detection += detection_started.elapsed().as_secs_f64();
    timings.lines += lines.len();

    // Fingerprint every line first, then recognize only the cache misses. A
    // hit reuses its cached matches re-placed at the line's new position,
    // which is what makes scrolling text cheap.
    let fingerprint_started = Instant::now();
    let mut bounds = Vec::with_capacity(lines.len());
    let mut thumbs: Vec<Option<LineThumb>> = Vec::with_capacity(lines.len());
    let mut cached: Vec<Option<Vec<CachedMatch>>> = Vec::with_capacity(lines.len());
    let mut misses = Vec::new();
    for (index, &line) in lines.iter().enumerate() {
        // A line too short to hold a target skips recognition entirely; it can
        // produce no match, so caching an empty result would only cost work.
        let usable = line_may_hold_target(line).then_some(line);
        if usable.is_none() {
            timings.skipped += 1;
        }
        let thumb = usable.map(|rect| line_thumb(rgb, width, height, rect));
        let hit = match thumb.as_ref() {
            Some(thumb) => {
                let matches = {
                    let cache = cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    cache.settled_empty(thumb).then(Vec::new)
                };
                if matches.is_none() {
                    misses.push(index);
                } else {
                    timings.cache_hits += 1;
                }
                matches
            }
            None => None,
        };
        bounds.push(usable);
        thumbs.push(thumb);
        cached.push(hit);
    }
    timings.fingerprint += fingerprint_started.elapsed().as_secs_f64();
    timings.cache_misses += misses.len();

    if !misses.is_empty() {
        let missed_boxes: Vec<(i32, i32, i32, i32)> =
            misses.iter().map(|&index| lines[index]).collect();
        let recognition_started = Instant::now();
        let recognized = engine
            .recognize(rgb, width, height, &missed_boxes, REC_MAX_WIDTH)
            .context("text recognition failed while scanning")?;
        timings.recognition += recognition_started.elapsed().as_secs_f64();
        timings.recognized += missed_boxes.len();
        let matching_started = Instant::now();
        for (&line_index, line) in misses.iter().zip(recognized.iter()) {
            let matches = cached_matches(line, time);
            if let Some(thumb) = thumbs[line_index].take() {
                cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .record(thumb, !matches.is_empty());
            }
            cached[line_index] = Some(matches);
        }
        timings.matching += matching_started.elapsed().as_secs_f64();
    }

    let mut rects = Vec::new();
    for index in 0..lines.len() {
        let Some(line_rect) = bounds[index] else {
            continue;
        };
        let Some(matches) = cached[index].as_ref() else {
            continue;
        };
        for matched in matches {
            if let Some(rect) = place_match(line_rect, matched, width, height) {
                rects.push(TextMatch {
                    rect,
                    weak: matched.weak,
                });
            }
        }
    }
    if let Some((strip, previous)) = reuse {
        // Text that was already recognized only moved with the page. Shift its
        // matches onto this sample and merge the strip's fresh ones into them,
        // so a value whose line is read again never ends up with two masks or
        // a mask narrower than either read.
        let (dx, dy) = strip.shift;
        let mut remembered: Vec<TextMatch> = Vec::with_capacity(previous.len() + rects.len());
        for found in previous {
            let rect = found.rect;
            let moved = RedactionRect {
                left: rect.left + dx,
                top: rect.top + dy,
                right: rect.right + dx,
                bottom: rect.bottom + dy,
            };
            if let Some(moved) = clamped_to_frame(moved) {
                remembered.push(TextMatch {
                    rect: moved,
                    weak: found.weak,
                });
            }
        }
        for found in rects {
            match remembered
                .iter()
                .position(|earlier| iou(earlier.rect, found.rect) >= TRACK_IOU)
            {
                Some(index) => {
                    let earlier = remembered[index];
                    remembered[index] = TextMatch {
                        rect: bounding_union(earlier.rect, found.rect),
                        weak: earlier.weak && found.weak,
                    };
                }
                None => remembered.push(found),
            }
        }
        // The scroll estimate snaps to its own analysis grid, so the output
        // rects get a little slack. The undilated rects are what gets
        // remembered, so repeated reuse cannot grow a mask every sample.
        let emitted = remembered
            .iter()
            .filter_map(|found| {
                let rect = found.rect;
                clamped_to_frame(RedactionRect {
                    left: rect.left - SHIFT_SLACK,
                    top: rect.top - SHIFT_SLACK,
                    right: rect.right + SHIFT_SLACK,
                    bottom: rect.bottom + SHIFT_SLACK,
                })
                .map(|rect| TextMatch {
                    rect,
                    weak: found.weak,
                })
            })
            .collect();
        return Ok((emitted, remembered));
    }
    Ok((rects.clone(), rects))
}

/// Whether a line is wide enough to contain any target the matchers recognize.
/// The detector reports the line box, so the character count is estimated from
/// the line's width and height.
fn line_may_hold_target(bounds: (i32, i32, i32, i32)) -> bool {
    let width = f64::from((bounds.2 - bounds.0).max(0));
    let height = f64::from((bounds.3 - bounds.1).max(1));
    width / (height * CHAR_ADVANCE_RATIO) >= MIN_TARGET_LINE_CHARS
}

/// The sensitive runs recognized in `line`, in pixels relative to the line's
/// top-left (the character boxes the decoder produced).
fn cached_matches(line: &RecognizedLine, time: f64) -> Vec<CachedMatch> {
    let text = &line.text;
    if text.trim().is_empty() {
        return Vec::new();
    }
    collect_line(text);
    let matches = find_sensitive_detailed(text);
    if debug_matches() {
        for (range, rule) in &matches {
            let snippet: String = text
                .chars()
                .skip(range.start)
                .take(range.end.saturating_sub(range.start))
                .collect();
            eprintln!(
                "[apexshot-redact] text match rule={rule} line={text:?} match={snippet:?} t={time:.2}"
            );
        }
    }
    let first_ink = text.chars().position(|c| !c.is_whitespace());
    let last_ink = text
        .chars()
        .rev()
        .position(|c| !c.is_whitespace())
        .map(|offset| text.chars().count() - 1 - offset);
    matches
        .into_iter()
        .filter_map(|(range, rule)| {
            let selected = line.chars.get(range.clone())?;
            if selected.is_empty() {
                return None;
            }
            let mut left = i32::MAX;
            let mut top = i32::MAX;
            let mut right = i32::MIN;
            let mut bottom = i32::MIN;
            for item in selected {
                left = left.min(item.left);
                top = top.min(item.top);
                right = right.max(item.right);
                bottom = bottom.max(item.bottom);
            }
            (left < right && top < bottom).then_some(CachedMatch {
                left,
                top,
                right,
                bottom,
                starts_line: first_ink == Some(range.start),
                ends_line: last_ink.is_some_and(|last| range.end > last),
                weak: rule_is_weak(rule),
            })
        })
        .collect()
}

/// Re-place one cached run at the line's current pixel bounds and normalize it.
///
/// The decoder's per-character boxes can stop short at a run's ends, which
/// left the last characters of a value outside its mask. The run is padded by
/// a fraction of the line height, and a run that touches the line's own first
/// or last character reaches past the line box's edge: the detector's line box
/// sits a couple of pixels inside the laid-out glyph extents, so stopping at
/// the box left the line's last ink in the clear. Everything stays inside the
/// line box widened by that pad, so a run can grow past its glyphs without
/// drifting onto neighbouring text.
fn place_match(
    bounds: (i32, i32, i32, i32),
    matched: &CachedMatch,
    width: u32,
    height: u32,
) -> Option<RedactionRect> {
    let line_height = (bounds.3 - bounds.1).max(0);
    let pad = ((0.6 * f64::from(line_height)).round() as i32).max(PADDING_PX);
    let (line_left, line_right) = (bounds.0, bounds.2);
    let mut left = bounds.0 + matched.left - pad;
    let mut right = bounds.0 + matched.right + pad;
    if matched.starts_line {
        left = line_left - PADDING_PX;
    }
    if matched.ends_line {
        right = line_right + PADDING_PX;
    }
    left = left.clamp(line_left - pad, line_right + pad);
    right = right.clamp(line_left - pad, line_right + pad);
    let top = bounds.1 + matched.top - PADDING_PX;
    // The detector's line box ends at the glyph ink, while the laid-out box
    // runs to the font's descent a pixel below a run of digits or capitals.
    // One extra pixel at the bottom keeps a value's last laid-out row inside
    // its mask: the export draws one span per frame, so it has no neighbouring
    // rect to make up the shortfall.
    let bottom = bounds.1 + matched.bottom + PADDING_PX + 1;
    normalized_rect(left, top, right, bottom, width, height)
}

fn normalized_rect(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    width: u32,
    height: u32,
) -> Option<RedactionRect> {
    if left >= right || top >= bottom {
        return None;
    }
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    let left = f64::from(left.max(0)) / width;
    let top = f64::from(top.max(0)) / height;
    let right = (f64::from(right) / width).min(1.0);
    let bottom = (f64::from(bottom) / height).min(1.0);
    RedactionRect::from_corners((left, top), (right, bottom))
}

/// A line's pixels for the recognition cache: the crop resampled to half its
/// size (capped at [`LINE_KEY_MAX_HEIGHT`] rows and [`LINE_KEY_MAX_WIDTH`]
/// columns) as 8-bit luma, with the crop's own size.
/// Two reads of the same text compare equal through [`thumbs_match`] even when
/// the detector's box moved a pixel or two.
#[derive(Clone, Debug)]
struct LineThumb {
    crop_width: u32,
    crop_height: u32,
    width: u32,
    height: u32,
    luma: Vec<u8>,
}

fn line_thumb(
    rgb: &[u8],
    frame_width: u32,
    frame_height: u32,
    bounds: (i32, i32, i32, i32),
) -> LineThumb {
    let frame_width_i = frame_width as i32;
    let frame_height_i = frame_height as i32;
    let left = bounds.0.clamp(0, frame_width_i);
    let top = bounds.1.clamp(0, frame_height_i);
    let right = bounds.2.clamp(left, frame_width_i);
    let bottom = bounds.3.clamp(top, frame_height_i);
    let crop_width = (right - left).max(0) as u32;
    let crop_height = (bottom - top).max(0) as u32;

    let mut dest_width = 0u32;
    let mut dest_height = 0u32;
    let mut luma = Vec::new();
    if crop_width > 0 && crop_height > 0 {
        // Each direction keeps one fixed scale, never one fitted to the box:
        // a box that grew a pixel must not squeeze the whole line into fewer
        // rows or columns, or the same text could never match itself.
        dest_height = crop_height.div_ceil(2).clamp(1, LINE_KEY_MAX_HEIGHT);
        dest_width = crop_width.div_ceil(2).clamp(1, LINE_KEY_MAX_WIDTH);
        let frame_width_usize = frame_width.max(1) as usize;
        let frame_height_usize = frame_height.max(1) as usize;
        luma.reserve((dest_width * dest_height) as usize);
        for row in 0..dest_height {
            let source_y = top as usize
                + (u64::from(row) * u64::from(crop_height) / u64::from(dest_height)) as usize;
            let source_y = source_y.min(frame_height_usize - 1);
            for column in 0..dest_width {
                let source_x = left as usize
                    + (u64::from(column) * u64::from(crop_width) / u64::from(dest_width)) as usize;
                let source_x = source_x.min(frame_width_usize - 1);
                let index = (source_y * frame_width_usize + source_x) * 3;
                let value = match rgb.get(index..index + 3) {
                    Some(pixel) => {
                        (u32::from(pixel[0]) * 299
                            + u32::from(pixel[1]) * 587
                            + u32::from(pixel[2]) * 114)
                            / 1000
                    }
                    None => 0,
                };
                luma.push(value as u8);
            }
        }
    }

    LineThumb {
        crop_width,
        crop_height,
        width: dest_width,
        height: dest_height,
        luma,
    }
}

/// Whether two thumbnails show the same line. Their crops must be nearly the
/// same size; `b` is then compared with `a` at every small shift over the
/// area both cover, and they match when, at some shift, every
/// [`LINE_MATCH_BLOCK`]-square block's mean absolute difference is at most
/// [`LINE_MATCH_BLOCK_DIFF`] and the whole area's at most
/// [`LINE_MATCH_MEAN_DIFF`].
fn thumbs_match(a: &LineThumb, b: &LineThumb) -> bool {
    if a.crop_width.abs_diff(b.crop_width) > LINE_MATCH_WIDTH_SLACK
        || a.crop_height.abs_diff(b.crop_height) > LINE_MATCH_HEIGHT_SLACK
        || a.height.abs_diff(b.height) > 1
        || a.width.abs_diff(b.width) > 2
        || a.luma.is_empty()
        || b.luma.is_empty()
    {
        return false;
    }
    let aw = a.width as i32;
    let ah = a.height as i32;
    let bw = b.width as i32;
    let bh = b.height as i32;
    let min_width = aw.min(bw);
    for dy in -LINE_MATCH_SHIFT_Y..=LINE_MATCH_SHIFT_Y {
        for dx in -LINE_MATCH_SHIFT_X..=LINE_MATCH_SHIFT_X {
            let x0 = (-dx).max(0);
            let x1 = aw.min(bw - dx);
            let y0 = (-dy).max(0);
            let y1 = ah.min(bh - dy);
            if x1 - x0 < (min_width - 4).max(1) || y1 - y0 < (ah - 2).max(1) {
                continue;
            }
            let mut max_block_diff = 0u32;
            let mut total_diff = 0u64;
            let mut total_pixels = 0u64;
            let mut by = y0;
            while by < y1 {
                let mut bx = x0;
                while bx < x1 {
                    let mut block_sum = 0u32;
                    let mut block_pixels = 0u32;
                    for y in by..(by + LINE_MATCH_BLOCK).min(y1) {
                        for x in bx..(bx + LINE_MATCH_BLOCK).min(x1) {
                            let left = a.luma[(y * aw + x) as usize];
                            let right = b.luma[((y + dy) * bw + (x + dx)) as usize];
                            block_sum += u32::from(left.abs_diff(right));
                            block_pixels += 1;
                        }
                    }
                    max_block_diff = max_block_diff.max(block_sum / block_pixels);
                    total_diff += u64::from(block_sum);
                    total_pixels += u64::from(block_pixels);
                    bx += LINE_MATCH_BLOCK;
                }
                by += LINE_MATCH_BLOCK;
            }
            if max_block_diff <= LINE_MATCH_BLOCK_DIFF
                && total_diff / total_pixels <= u64::from(LINE_MATCH_MEAN_DIFF)
            {
                return true;
            }
        }
    }
    false
}

impl TextTrack {
    /// Whether the track is evidence enough to mask. A value only weak rules
    /// matched must be read on more than one sample: a misread that happens
    /// to look like a phone number or a token rarely repeats exactly, while a
    /// real value stays on screen.
    fn corroborated(&self) -> bool {
        self.detections.len() >= MIN_WEAK_DETECTIONS
            || self.detections.iter().any(|detection| !detection.weak)
    }

    fn last_time(&self) -> f64 {
        self.detections
            .last()
            .map_or(f64::NEG_INFINITY, |detection| detection.time)
    }

    /// Prediction for matching. While the measured scroll is known it carries
    /// the rect from the track's last detection. A fast scroll moves a whole
    /// value between samples, so the stale box would sit where the next line
    /// has already arrived and that line would steal the track. Otherwise fall
    /// back to constant velocity from the last two detections.
    fn predict(&self, time: f64, motion: Option<&ScrollMotion>) -> RedactionRect {
        let last = self
            .detections
            .last()
            .expect("a track always holds a detection");
        if let Some((dx, dy)) = motion.and_then(|motion| motion.displacement(last.time, time)) {
            return RedactionRect {
                left: last.rect.left + dx,
                top: last.rect.top + dy,
                right: last.rect.right + dx,
                bottom: last.rect.bottom + dy,
            };
        }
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

fn velocity_between(a: &TextDetection, b: &TextDetection) -> (f64, f64) {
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

/// Match one detection against a track's predicted rect. `None` means the
/// detection is a different value.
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

/// Greedily assign detections to the best unclaimed track, or start a new one.
/// A track is matched by its predicted rect, so a value that scrolled between
/// samples keeps the same mask instead of starting a second one.
fn update_tracks(
    tracks: &mut Vec<TextTrack>,
    rects: &[TextMatch],
    time: f64,
    motion: Option<&ScrollMotion>,
) {
    let mut claimed = vec![false; tracks.len()];
    for &TextMatch { rect, weak } in rects {
        let mut best: Option<(usize, f64)> = None;
        for (index, track) in tracks.iter().enumerate() {
            if claimed[index] || time - track.last_time() > MAX_MISS_SECONDS + 1e-9 {
                continue;
            }
            if let Some(quality) = match_quality(track.predict(time, motion), rect) {
                if best.map_or(true, |(_, best_quality)| quality > best_quality) {
                    best = Some((index, quality));
                }
            }
        }
        if let Some((index, _)) = best {
            claimed[index] = true;
            tracks[index]
                .detections
                .push(TextDetection { time, rect, weak });
        } else {
            tracks.push(TextTrack {
                detections: vec![TextDetection { time, rect, weak }],
                last_miss: None,
            });
            claimed.push(true);
        }
    }
    // A track this sample did not match was taken and missed the value.
    for (index, track) in tracks.iter_mut().enumerate() {
        if !claimed[index] {
            track.last_miss = Some(time);
        }
    }
}

/// Retire the tracks that can no longer be matched. Their spans are complete,
/// but they are held in `pending` until the scan ends so two tracks for the
/// same value can still be merged before either becomes a mask.
fn finalize_expired_tracks(
    tracks: &mut Vec<TextTrack>,
    time: f64,
    pending: &mut Vec<TextTrack>,
) -> usize {
    if tracks
        .iter()
        .all(|track| time - track.last_time() <= MAX_MISS_SECONDS + 1e-9)
    {
        return 0;
    }
    let mut active = Vec::with_capacity(tracks.len());
    let mut retired = 0usize;
    for track in tracks.drain(..) {
        if time - track.last_time() > MAX_MISS_SECONDS + 1e-9 {
            retired += 1;
            pending.push(track);
        } else {
            active.push(track);
        }
    }
    *tracks = active;
    retired
}

/// Merge tracks that turned out to be the same value, then build their spans.
/// Two tracks appear for one value when an edge-truncated read is too small to
/// match the next full read (a `same_size` failure); both masks then draw and
/// the black area grows or shrinks when one of them ends.
fn finalize_all_tracks(
    pending: &mut Vec<TextTrack>,
    tracks: &mut Vec<TextTrack>,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    width: u32,
    height: u32,
    masks: &mut Vec<RedactionMask>,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let mut all = std::mem::take(pending);
    all.append(tracks);
    for track in merge_duplicate_tracks(all, motion) {
        if !track.corroborated() {
            continue;
        }
        finalize_track(
            track, duration, motion, frame_step, width, height, masks, span_count,
        )?;
    }
    Ok(())
}

/// Drop text masks whose every frame is already covered by another surviving
/// mask's box at that frame.
///
/// A read can split one value into a sub-box mask and a full mask, and both
/// then draw; the sub-box adds no coverage, and its own last frame can shrink
/// the union when the page is scrolling. Smallest masks are considered first,
/// so two mutually redundant masks never both drop. This is coverage-safe:
/// every frame of a dropped mask is contained in a mask that survives.
fn drop_redundant_text_masks(masks: &mut Vec<RedactionMask>) -> Vec<usize> {
    let area =
        |rect: RedactionRect| (rect.right - rect.left).max(0.0) * (rect.bottom - rect.top).max(0.0);
    if masks.len() < 2 {
        return (0..masks.len()).collect();
    }
    let mask_area = |mask: &RedactionMask| {
        mask.spans
            .iter()
            .map(|span| area(span.rect))
            .fold(0.0_f64, f64::max)
    };
    let mut order: Vec<usize> = (0..masks.len()).collect();
    order.sort_by(|&left, &right| mask_area(&masks[left]).total_cmp(&mask_area(&masks[right])));
    let mut removed = vec![false; masks.len()];
    for &index in &order {
        if removed[index] || masks[index].spans.is_empty() {
            continue;
        }
        let redundant = masks[index].spans.iter().all(|span| {
            let span_area = area(span.rect);
            if span_area <= 0.0 {
                return false;
            }
            (0..masks.len()).any(|other| {
                if other == index || removed[other] {
                    return false;
                }
                masks[other].spans.iter().any(|candidate| {
                    if candidate.start > span.start + 1e-9 || candidate.end < span.end - 1e-9 {
                        return false;
                    }
                    let width = (candidate.rect.right.min(span.rect.right)
                        - candidate.rect.left.max(span.rect.left))
                    .max(0.0);
                    let height = (candidate.rect.bottom.min(span.rect.bottom)
                        - candidate.rect.top.max(span.rect.top))
                    .max(0.0);
                    width * height >= 0.9 * span_area
                })
            })
        });
        if redundant {
            removed[index] = true;
        }
    }
    let kept: Vec<usize> = removed
        .iter()
        .enumerate()
        .filter_map(|(index, &was_removed)| (!was_removed).then_some(index))
        .collect();
    let mut cursor = 0usize;
    masks.retain(|_| {
        let keep = !removed[cursor];
        cursor += 1;
        keep
    });
    kept
}

/// Largest usable detection of a track, ignoring boxes truncated by a frame
/// edge unless every detection is truncated.
fn track_extent(track: &TextTrack) -> (f64, f64) {
    let mut widest = 0.0_f64;
    let mut tallest = 0.0_f64;
    let mut saw_usable = false;
    for detection in track
        .detections
        .iter()
        .filter(|detection| !touches_frame_edge(detection.rect))
    {
        saw_usable = true;
        widest = widest.max(detection.rect.right - detection.rect.left);
        tallest = tallest.max(detection.rect.bottom - detection.rect.top);
    }
    if !saw_usable {
        for detection in &track.detections {
            widest = widest.max(detection.rect.right - detection.rect.left);
            tallest = tallest.max(detection.rect.bottom - detection.rect.top);
        }
    }
    (widest, tallest)
}

/// A track whose every detection is cut by a frame edge: its boxes are
/// truncated, so neither their size nor their centre can be trusted.
fn track_is_truncated(track: &TextTrack) -> bool {
    track
        .detections
        .iter()
        .all(|detection| touches_frame_edge(detection.rect))
}

fn track_size_matches(a: &TextTrack, b: &TextTrack) -> bool {
    let (width_a, height_a) = track_extent(a);
    let (width_b, height_b) = track_extent(b);
    if width_a <= 0.0 || height_a <= 0.0 || width_b <= 0.0 || height_b <= 0.0 {
        return false;
    }
    let rect_a = RedactionRect {
        left: 0.0,
        top: 0.0,
        right: width_a,
        bottom: height_a,
    };
    let rect_b = RedactionRect {
        left: 0.0,
        top: 0.0,
        right: width_b,
        bottom: height_b,
    };
    // `same_size` is a ratio test in `0.6..=1.6`; check both directions so a
    // truncated smaller read still matches the full one.
    same_size(rect_a, rect_b) || same_size(rect_b, rect_a)
}

/// Whether two tracks describe the same value. They must have a compatible
/// size and a page-space centre within half the smaller box, and their time
/// ranges must overlap or sit within `2 * MAX_MISS_SECONDS` of each other
/// across a confident scroll. A track whose every read is truncated by a
/// frame edge has no trustworthy size, so it is judged by the other track's
/// box instead.
fn tracks_are_same_value(a: &TextTrack, b: &TextTrack, motion: Option<&ScrollMotion>) -> bool {
    let first_a = a
        .detections
        .first()
        .expect("a track always holds a detection")
        .time;
    let last_a = a
        .detections
        .last()
        .expect("a track always holds a detection")
        .time;
    let first_b = b
        .detections
        .first()
        .expect("a track always holds a detection")
        .time;
    let last_b = b
        .detections
        .last()
        .expect("a track always holds a detection")
        .time;
    let overlap = first_a <= last_b + 1e-9 && first_b <= last_a + 1e-9;

    let truncated_a = track_is_truncated(a);
    let truncated_b = track_is_truncated(b);
    let mut closest: Option<(f64, &TextDetection, &TextDetection)> = None;
    for detection_a in &a.detections {
        for detection_b in &b.detections {
            let distance = (detection_a.time - detection_b.time).abs();
            if closest.map_or(true, |(nearest, _, _)| distance < nearest) {
                closest = Some((distance, detection_a, detection_b));
            }
        }
    }
    let Some((_, detection_a, detection_b)) = closest else {
        return false;
    };
    let page_centre = |detection: &TextDetection| {
        let (x, y) = rect_center(detection.rect);
        match motion {
            Some(motion) => {
                let (offset_x, offset_y) = motion.offset(detection.time);
                (x - offset_x, y - offset_y)
            }
            None => (x, y),
        }
    };
    let (ax, ay) = page_centre(detection_a);
    let (bx, by) = page_centre(detection_b);

    // A truncated read can be far smaller than the value (only its visible
    // part), so `same_size` would reject the pair. Its box is untrustworthy
    // anyway: when exactly one side is truncated, judge the centres against
    // the full track's box and skip the size test.
    if truncated_a == truncated_b && !track_size_matches(a, b) {
        return false;
    }
    // Half the full box when one side is truncated, otherwise half the
    // smaller detection, as two trusted reads of one value cannot be further
    // apart than that.
    let (half_width, half_height) = if truncated_a && !truncated_b {
        let (width, height) = track_extent(b);
        (width / 2.0, height / 2.0)
    } else if truncated_b && !truncated_a {
        let (width, height) = track_extent(a);
        (width / 2.0, height / 2.0)
    } else {
        (
            (detection_a.rect.right - detection_a.rect.left)
                .min(detection_b.rect.right - detection_b.rect.left)
                / 2.0,
            (detection_a.rect.bottom - detection_a.rect.top)
                .min(detection_b.rect.bottom - detection_b.rect.top)
                / 2.0,
        )
    };
    if (ax - bx).abs() > half_width || (ay - by).abs() > half_height {
        return false;
    }
    if overlap {
        return true;
    }
    let (earlier_last, later_first) = if last_a < first_b {
        (last_a, first_b)
    } else {
        (last_b, first_a)
    };
    if later_first - earlier_last > 2.0 * MAX_MISS_SECONDS + 1e-9 {
        return false;
    }
    motion.map_or(true, |motion| {
        motion.displacement(earlier_last, later_first).is_some()
    })
}

fn merge_tracks(a: TextTrack, b: TextTrack) -> TextTrack {
    let TextTrack {
        detections: mut all,
        last_miss: last_miss_a,
    } = a;
    let TextTrack {
        detections: mut other,
        last_miss: last_miss_b,
    } = b;
    all.append(&mut other);
    all.sort_by(|left, right| left.time.total_cmp(&right.time));
    let mut detections: Vec<TextDetection> = Vec::with_capacity(all.len());
    for detection in all {
        if let Some(previous) = detections.last_mut() {
            if (previous.time - detection.time).abs() <= 1e-9 {
                let previous_area = (previous.rect.right - previous.rect.left)
                    * (previous.rect.bottom - previous.rect.top);
                let detection_area = (detection.rect.right - detection.rect.left)
                    * (detection.rect.bottom - detection.rect.top);
                if detection_area > previous_area {
                    *previous = detection;
                }
                continue;
            }
        }
        detections.push(detection);
    }
    let last_miss = match (last_miss_a, last_miss_b) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(missed), None) | (None, Some(missed)) => Some(missed),
        (None, None) => None,
    };
    TextTrack {
        detections,
        last_miss,
    }
}

/// Merge every pair of tracks that turns out to be the same value. Merging
/// changes a track's size and centre, so repeat until no pair matches.
fn merge_duplicate_tracks(
    mut tracks: Vec<TextTrack>,
    motion: Option<&ScrollMotion>,
) -> Vec<TextTrack> {
    loop {
        let mut pair = None;
        'search: for first in 0..tracks.len() {
            for second in (first + 1)..tracks.len() {
                if tracks_are_same_value(&tracks[first], &tracks[second], motion) {
                    pair = Some((first, second));
                    break 'search;
                }
            }
        }
        let Some((first, second)) = pair else {
            break;
        };
        let later = tracks.remove(second);
        let earlier = tracks.remove(first);
        tracks.push(merge_tracks(earlier, later));
    }
    tracks
}

/// Test-only record of the detections behind each mask, in mask order, so the
/// scrolling-clip measurement can explain why two masks cover one value.
#[cfg(test)]
static FINALIZED_TRACKS: Mutex<Vec<Vec<(f64, RedactionRect)>>> = Mutex::new(Vec::new());

fn finalize_track(
    track: TextTrack,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    width: u32,
    height: u32,
    masks: &mut Vec<RedactionMask>,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let spans = track_spans(
        &track, duration, motion, frame_step, width, height, span_count,
    )?;
    if !spans.is_empty() {
        #[cfg(test)]
        FINALIZED_TRACKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(
                track
                    .detections
                    .iter()
                    .map(|detection| (detection.time, detection.rect))
                    .collect(),
            );
        masks.push(RedactionMask {
            kind: RedactionKind::Text,
            spans,
        });
    }
    Ok(())
}

/// The rigid box one track carries: the largest detection it saw off the
/// frame's edges, plus a constant margin, and the detections that position it.
/// A detection whose box reaches a frame edge is truncated by the frame, and
/// one much smaller than the track's largest is a partial read; neither can
/// position the box, though a track where every read is clipped still uses
/// them.
fn rigid_geometry(track: &TextTrack, width: u32, height: u32) -> (f64, f64, Vec<TextDetection>) {
    let on_screen: Vec<TextDetection> = track
        .detections
        .iter()
        .copied()
        .filter(|detection| !touches_frame_edge(detection.rect))
        .collect();
    let usable = if on_screen.is_empty() {
        track.detections.clone()
    } else {
        on_screen
    };
    let mut widest = 0.0_f64;
    let mut tallest = 0.0_f64;
    for detection in &usable {
        widest = widest.max(detection.rect.right - detection.rect.left);
        tallest = tallest.max(detection.rect.bottom - detection.rect.top);
    }
    let full: Vec<TextDetection> = usable
        .iter()
        .copied()
        .filter(|detection| {
            detection.rect.right - detection.rect.left >= MIN_FULL_READ_RATIO * widest
                && detection.rect.bottom - detection.rect.top >= MIN_FULL_READ_RATIO * tallest
        })
        .collect();
    let anchors = if full.is_empty() { usable } else { full };
    let margin_x = MARGIN_PX / f64::from(width.max(1));
    let margin_y = MARGIN_PX / f64::from(height.max(1));
    (widest + 2.0 * margin_x, tallest + 2.0 * margin_y, anchors)
}

fn touches_frame_edge(rect: RedactionRect) -> bool {
    rect.left <= EDGE_TOUCH
        || rect.top <= EDGE_TOUCH
        || rect.right >= 1.0 - EDGE_TOUCH
        || rect.bottom >= 1.0 - EDGE_TOUCH
}

fn rigid_rect(centre: (f64, f64), width: f64, height: f64) -> RedactionRect {
    RedactionRect {
        left: centre.0 - width / 2.0,
        top: centre.1 - height / 2.0,
        right: centre.0 + width / 2.0,
        bottom: centre.1 + height / 2.0,
    }
}

/// Centre of a track's rigid box at `time`, in normalized frame coordinates.
///
/// Between two detections whose interval the measured scroll explains, the
/// value keeps its page-space position and rides the offset: the anchors'
/// disagreement is spread smoothly across the interval instead of snapping
/// the box when a new read takes over. Without a confident scroll the two
/// detection centres are interpolated directly. Outside the detections the box
/// rides the scroll from the nearest anchor, falling back to the detections'
/// own velocity when the interval cannot be measured.
fn track_centre(anchors: &[TextDetection], motion: Option<&ScrollMotion>, time: f64) -> (f64, f64) {
    let first = anchors.first().expect("a track always holds a detection");
    let last = anchors.last().expect("a track always holds a detection");
    if time < first.time - 1e-9 {
        let (x, y) = rect_center(first.rect);
        if let Some(motion) = motion {
            // Ride the measured offset when the interval is confident, and
            // still ride it while the page is moving even if a single step's
            // confidence dipped: a velocity fallback of (0, 0) would freeze
            // the box in place while the page scrolls under it.
            if motion.displacement(time, first.time).is_some() || motion.is_moving(time, MOVING_PAD)
            {
                let (offset_x, offset_y) = motion.offset(time);
                let (anchor_x, anchor_y) = motion.offset(first.time);
                return (x + offset_x - anchor_x, y + offset_y - anchor_y);
            }
        }
        let (velocity_x, velocity_y) = if anchors.len() >= 2 {
            velocity_between(&anchors[0], &anchors[1])
        } else {
            (0.0, 0.0)
        };
        let elapsed = time - first.time;
        return (x + velocity_x * elapsed, y + velocity_y * elapsed);
    }
    if time > last.time + 1e-9 {
        let (x, y) = rect_center(last.rect);
        if let Some(motion) = motion {
            if motion.displacement(last.time, time).is_some() || motion.is_moving(time, MOVING_PAD)
            {
                let (offset_x, offset_y) = motion.offset(time);
                let (anchor_x, anchor_y) = motion.offset(last.time);
                return (x + offset_x - anchor_x, y + offset_y - anchor_y);
            }
        }
        let (velocity_x, velocity_y) = if anchors.len() >= 2 {
            velocity_between(&anchors[anchors.len() - 2], &anchors[anchors.len() - 1])
        } else {
            (0.0, 0.0)
        };
        let elapsed = time - last.time;
        return (x + velocity_x * elapsed, y + velocity_y * elapsed);
    }
    if anchors.len() == 1 {
        return rect_center(first.rect);
    }
    let mut segment = anchors.len() - 2;
    for index in 0..anchors.len() - 1 {
        if time <= anchors[index + 1].time + 1e-9 {
            segment = index;
            break;
        }
    }
    let a = &anchors[segment];
    let b = &anchors[segment + 1];
    if (b.time - a.time).abs() <= 1e-9 {
        return rect_center(b.rect);
    }
    let fraction = ((time - a.time) / (b.time - a.time)).clamp(0.0, 1.0);
    let (ax, ay) = rect_center(a.rect);
    let (bx, by) = rect_center(b.rect);
    if let Some(motion) = motion {
        if motion.displacement(a.time, b.time).is_some() {
            let (offset_a_x, offset_a_y) = motion.offset(a.time);
            let (offset_b_x, offset_b_y) = motion.offset(b.time);
            let (offset_t_x, offset_t_y) = motion.offset(time);
            let page_ax = ax - offset_a_x;
            let page_ay = ay - offset_a_y;
            let page_bx = bx - offset_b_x;
            let page_by = by - offset_b_y;
            let page_x = page_ax + (page_bx - page_ax) * fraction;
            let page_y = page_ay + (page_by - page_ay) * fraction;
            return (offset_t_x + page_x, offset_t_y + page_y);
        }
    }
    (ax + (bx - ax) * fraction, ay + (by - ay) * fraction)
}

/// Build ordered, non-overlapping spans for one track.
///
/// A value does not change size while the page scrolls, so every frame gets
/// the same rigid box, positioned by the measured scroll and corrected slowly
/// towards each new detection instead of jumping to it. One span per native
/// source frame carries that frame's box at the frame's own time: no union of
/// a read before and a read after, and no dilation by the frame's motion, both
/// of which made the box breathe while the value moved. The track is extended
/// backward and forward along the scroll by one text sample interval while the
/// page is still and two while it moves (or until the value leaves the frame, a
/// cut arrives, or the page has been still for long enough), so a value that
/// scrolls in or out between samples stays covered. A track still alive when
/// the recording ends holds its box to the duration. Spans are snapped to the
/// frame grid like the face pass so the export's half-frame activation never
/// switches to the next span inside a frame.
fn track_spans(
    track: &TextTrack,
    duration: f64,
    motion: Option<&ScrollMotion>,
    frame_step: f64,
    width: u32,
    height: u32,
    span_count: &mut usize,
) -> anyhow::Result<Vec<RedactionSpan>> {
    let mut spans = Vec::new();
    let (rigid_width, rigid_height, anchors) = rigid_geometry(track, width, height);
    let first = *anchors.first().expect("a track always holds a detection");
    let last = *anchors.last().expect("a track always holds a detection");
    let place = |time: f64| {
        rigid_rect(
            track_centre(&anchors, motion, time),
            rigid_width,
            rigid_height,
        )
    };
    // The frame whose box starts at or after `time`.
    let frame_at_or_after = |time: f64| ((time / frame_step) - 1e-9).ceil() as i64;

    // Lead: before the first detection the box rides the scroll from that
    // anchor, or follows the detections' velocity when no scroll is measured.
    let lead_start = if first.time <= 0.0 {
        first.time
    } else {
        motion
            .and_then(|motion| {
                motion
                    .lead_spans_unregioned(first.rect, first.time, duration, false, STEP)
                    .first()
                    .map(|&(start, _, _)| start)
            })
            .unwrap_or_else(|| (first.time - STEP).max(0.0))
    };
    let first_frame = frame_at_or_after(first.time);
    for frame in frame_at_or_after(lead_start)..first_frame {
        let start = frame as f64 * frame_step;
        let end = start + frame_step;
        let rect = place(start);
        // The box keeps its rigid size; only a frame whose box has left the
        // scrolling content is dropped, so the viewport's own noisy edge
        // cannot make the box breathe as a value enters or leaves.
        if frame + 1 != first_frame && !on_scrolling_content(motion, rect, (start + end) * 0.5) {
            continue;
        }
        push_subspan(&mut spans, start, end, rect, duration, span_count)?;
    }

    // Between two detections the value is genuinely on screen there, so every
    // frame carries the rigid box exactly; there is no union to trim and no
    // reason to clip it to the changed-pixel viewport, whose own edge moves
    // with the exposed strip and made the box breathe frame to frame.
    for pair in anchors.windows(2) {
        let start_frame = frame_at_or_after(pair[0].time);
        let end_frame = frame_at_or_after(pair[1].time);
        for frame in start_frame..end_frame {
            let start = frame as f64 * frame_step;
            let end = start + frame_step;
            push_subspan(&mut spans, start, end, place(start), duration, span_count)?;
        }
    }

    // Tail: after the last detection the box rides the scroll from that
    // anchor. The first tail frame holds the detection and stays whole; the
    // rest only cover the part of the value still inside the scrolling
    // content.
    let tail_end = if last.time >= duration - 1e-9 {
        last.time
    } else {
        motion
            .and_then(|motion| {
                motion
                    .lead_spans_unregioned(last.rect, last.time, duration, true, STEP)
                    .last()
                    .map(|&(_, end, _)| end)
            })
            .unwrap_or_else(|| (last.time + STEP).min(duration))
    };
    let last_frame = frame_at_or_after(last.time);
    for frame in last_frame..frame_at_or_after(tail_end) {
        let start = frame as f64 * frame_step;
        let end = start + frame_step;
        let rect = place(start);
        if frame != last_frame && !on_scrolling_content(motion, rect, (start + end) * 0.5) {
            continue;
        }
        push_subspan(&mut spans, start, end, rect, duration, span_count)?;
    }

    // A track whose last detection is close to the recording's end and that
    // was never missed afterwards is still on screen when the video stops: the
    // still-page tail stops after a few quiet frames, so hold the value to the
    // duration. It follows the measured scroll when the page still moves and
    // holds the last position when it does not. The detection frame itself is
    // always visible; a held frame that starts after it only covers what is
    // still inside the page.
    let held_from = spans.last().map_or(last.time, |span| span.end);
    if held_from < duration - 1e-9
        && duration - last.time <= STEP + 1e-9
        && track
            .last_miss
            .map_or(true, |missed| missed <= last.time + 1e-9)
    {
        let whole = held_from <= last.time + 1e-9;
        let hold_start = frame_at_or_after(held_from);
        let hold_end = frame_at_or_after(duration).max(hold_start + 1);
        for frame in hold_start..hold_end {
            let start = frame as f64 * frame_step;
            let end = ((frame + 1) as f64 * frame_step).min(duration);
            if end <= start {
                break;
            }
            let rect = place(start);
            if !whole && !on_scrolling_content(motion, rect, (start + end) * 0.5) {
                continue;
            }
            push_subspan(&mut spans, start, end, rect, duration, span_count)?;
        }
    }
    // The one-frame boundary margin the face pass gets from its alignment is
    // emitted here instead, with the box placed at that frame's own time. The
    // text spans are otherwise aligned without padding, so no frame ever
    // carries a neighbour's rect and goes stale while the page scrolls.
    if let Some(first) = spans.first().map(|span| span.start) {
        if first > 1e-9 {
            let start = (first - frame_step).max(0.0);
            let rect = place(start);
            if on_scrolling_content(motion, rect, start + frame_step * 0.5) {
                if let Some(rect) = clamped_to_frame(rect) {
                    anyhow::ensure!(
                        *span_count < MAX_SPANS,
                        "text detection produced more than {MAX_SPANS} redaction spans"
                    );
                    spans.insert(
                        0,
                        RedactionSpan {
                            start,
                            end: first,
                            rect,
                        },
                    );
                    *span_count += 1;
                }
            }
        }
    }
    if let Some(last_end) = spans.last().map(|span| span.end) {
        if last_end < duration - 1e-9 {
            let end = (last_end + frame_step).min(duration);
            let rect = place(last_end);
            if on_scrolling_content(motion, rect, (last_end + end) * 0.5) {
                push_subspan(&mut spans, last_end, end, rect, duration, span_count)?;
            }
        }
    }
    frame_align_spans_exact(&mut spans, duration, frame_step);
    Ok(spans)
}

/// Whether a rigid box that rides the scroll without holding a detection still
/// covers part of the scrolling content at `time`. Such a box is dropped once
/// the value has left the page, but it is not trimmed to the viewport's edge:
/// that edge follows the noisy changed-pixel strip and trimming it made the
/// mask change size from frame to frame.
fn on_scrolling_content(motion: Option<&ScrollMotion>, rect: RedactionRect, time: f64) -> bool {
    match motion.and_then(|motion| motion.viewport_at(time)) {
        Some(viewport) => {
            let overlap_width =
                (rect.right.min(viewport.right) - rect.left.max(viewport.left)).max(0.0);
            let overlap_height =
                (rect.bottom.min(viewport.bottom) - rect.top.max(viewport.top)).max(0.0);
            overlap_width > 0.0 && overlap_height > 0.0
        }
        None => true,
    }
}

fn push_subspan(
    spans: &mut Vec<RedactionSpan>,
    start: f64,
    end: f64,
    rect: RedactionRect,
    duration: f64,
    span_count: &mut usize,
) -> anyhow::Result<()> {
    let mut start = start.clamp(0.0, duration);
    let end = end.clamp(0.0, duration);
    if end <= start {
        return Ok(());
    }
    // A value riding the scroll past an edge gets a rect that leaves the
    // frame, and a mask with any part outside the unit square fails
    // validation, which aborts the export. Trim to what is still on screen;
    // the part outside a frame cannot be visible, so trimming never uncovers.
    let Some(rect) = clamped_to_frame(rect) else {
        return Ok(());
    };
    if let Some(previous) = spans.last() {
        if start < previous.end {
            start = previous.end;
        }
    }
    if end <= start {
        return Ok(());
    }
    if let Some(previous) = spans.last_mut() {
        if previous.rect == rect && (start - previous.end).abs() <= 1e-9 {
            previous.end = end;
            return Ok(());
        }
    }
    anyhow::ensure!(
        *span_count < MAX_SPANS,
        "text detection produced more than {MAX_SPANS} redaction spans"
    );
    spans.push(RedactionSpan { start, end, rect });
    *span_count += 1;
    Ok(())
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

fn bounding_union(a: RedactionRect, b: RedactionRect) -> RedactionRect {
    RedactionRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn iou(a: RedactionRect, b: RedactionRect) -> f64 {
    let width = (a.right.min(b.right) - a.left.max(b.left)).max(0.0);
    let height = (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0.0);
    let overlap = width * height;
    if overlap <= 0.0 {
        return 0.0;
    }
    let area_a = (a.right - a.left) * (a.bottom - a.top);
    let area_b = (b.right - b.left) * (b.bottom - b.top);
    overlap / (area_a + area_b - overlap)
}

fn scaled_dimensions(width: u32, height: u32) -> (u32, u32) {
    let width = width.max(1);
    let height = height.max(1);
    if width <= MAX_WIDTH {
        return (width, height);
    }
    let scaled_height = (f64::from(height) * f64::from(MAX_WIDTH) / f64::from(width)).round();
    (MAX_WIDTH, (scaled_height as u32).max(1))
}

fn thumbnail(rgb: &[u8], width: u32, height: u32) -> Vec<u8> {
    let width = width as usize;
    let height = height as usize;
    let mut out = vec![0u8; THUMB_WIDTH * THUMB_HEIGHT];
    for row in 0..THUMB_HEIGHT {
        let y = (row * height / THUMB_HEIGHT).min(height.saturating_sub(1));
        for column in 0..THUMB_WIDTH {
            let x = (column * width / THUMB_WIDTH).min(width.saturating_sub(1));
            let i = (y * width + x) * 3;
            let luma = (u32::from(rgb[i]) * 299
                + u32::from(rgb[i + 1]) * 587
                + u32::from(rgb[i + 2]) * 114)
                / 1000;
            out[row * THUMB_WIDTH + column] = luma as u8;
        }
    }
    out
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&left, &right)| u64::from(left.abs_diff(right)))
        .sum();
    sum as f64 / a.len().max(1) as f64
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
            anyhow::bail!("text scan cancelled");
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The validation clip, provided by `APEXSHOT_REDACT_CLIP`. The ignored
    /// measurements return early when it is unset.
    fn validation_clip() -> Option<PathBuf> {
        match std::env::var_os("APEXSHOT_REDACT_CLIP") {
            Some(path) => Some(PathBuf::from(path)),
            None => {
                eprintln!("[measure] set APEXSHOT_REDACT_CLIP to the validation clip");
                None
            }
        }
    }

    /// The ground-truth directory, provided by `APEXSHOT_REDACT_GT_DIR`. It
    /// holds `manifest.tsv` and the rendered frames.
    fn ground_truth_dir() -> Option<PathBuf> {
        match std::env::var_os("APEXSHOT_REDACT_GT_DIR") {
            Some(path) => Some(PathBuf::from(path)),
            None => {
                eprintln!("[gt] set APEXSHOT_REDACT_GT_DIR to the ground-truth directory");
                None
            }
        }
    }

    #[test]
    fn scaling_keeps_small_frames_and_caps_large_ones() {
        assert_eq!(scaled_dimensions(1280, 720), (1280, 720));
        assert_eq!(scaled_dimensions(3840, 2160), (1920, 1080));
        assert_eq!(scaled_dimensions(2560, 1080), (1920, 810));
    }

    #[test]
    fn an_unchanged_frame_measures_zero_distance() {
        let frame = vec![40u8; THUMB_WIDTH * THUMB_HEIGHT];
        assert!(mean_abs_diff(&frame, &frame) < CHANGE_THRESHOLD);
        let mut changed = frame.clone();
        changed[0] = changed[0].saturating_add(8);
        assert!(mean_abs_diff(&frame, &changed) > 0.0);
    }

    #[test]
    fn a_detection_map_becomes_expanded_frame_boxes() {
        // A 64x64 probability map with one 32x10 text block at (16, 20).
        let mut data = vec![0f32; 64 * 64];
        for y in 20..30 {
            for x in 16..48 {
                data[y * 64 + x] = 1.0;
            }
        }
        let output = Tensor::from_data(&[1usize, 1, 64, 64], data);
        let boxes = detection_boxes(&output, 64, 64, 640, 640);
        let &(left, top, right, bottom) = boxes
            .iter()
            .max_by_key(|&&(left, top, right, bottom)| (right - left) * (bottom - top))
            .expect("one text block");
        // The block is grown by 6 map pixels a side, then scaled by 10:
        // 26..58 by 14..36 becomes 260..580 by 140..360.
        assert!((left - 130).abs() <= 20, "left {left}");
        assert!((top - 170).abs() <= 20, "top {top}");
        assert!((right - 510).abs() <= 20, "right {right}");
        assert!((bottom - 330).abs() <= 20, "bottom {bottom}");
    }

    #[test]
    fn word_boxes_on_one_baseline_merge_into_one_line() {
        let joined = PpOcrEngine::merge_lines(vec![(10, 10, 60, 30), (65, 11, 120, 30)]);
        assert_eq!(joined, vec![(10, 10, 120, 30)]);

        let separate = PpOcrEngine::merge_lines(vec![(10, 10, 60, 30), (10, 80, 60, 100)]);
        assert_eq!(separate.len(), 2, "boxes on different baselines stay apart");
    }

    #[test]
    fn recognition_crops_keep_the_aspect_and_cap_the_width() {
        assert_eq!(
            recognition_crop_size(100, 20, REC_MAX_WIDTH),
            Some((48, 240))
        );
        assert_eq!(
            recognition_crop_size(2000, 20, REC_MAX_WIDTH),
            Some((48, REC_MAX_WIDTH)),
            "a very wide line is capped"
        );
        assert_eq!(
            recognition_crop_size(2000, 20, 1200),
            Some((48, 1200)),
            "the cap is the caller's"
        );
        assert_eq!(recognition_crop_size(3, 20, REC_MAX_WIDTH), None);
        assert_eq!(recognition_crop_size(100, 3, REC_MAX_WIDTH), None);
    }

    #[test]
    fn recognition_batches_share_one_padded_width() {
        let widths = [40usize, 60, 64, 65, 96, 97, 100, 300];
        let ranges = bucket_batches(&widths, |width| *width, 2);
        assert_eq!(ranges, vec![0..2, 2..3, 3..5, 5..7, 7..8]);
        for range in ranges {
            let bucket = padded_recognition_width(widths[range.start]);
            assert!(widths[range]
                .iter()
                .all(|width| padded_recognition_width(*width) == bucket));
        }
    }

    #[test]
    fn recognition_batches_sort_groups_of_at_most_sixty_four() {
        assert_eq!(batch_ranges(0, 64), Vec::<Range<usize>>::new());
        assert_eq!(batch_ranges(64, 64), vec![0..64]);
        assert_eq!(batch_ranges(130, 64), vec![0..64, 64..128, 128..130]);
    }

    /// A one-hot score tensor whose argmax sequence is `sequence`.
    fn score_tensor(timesteps: usize, classes: usize, sequence: &[usize]) -> Tensor {
        let mut data = vec![0f32; timesteps * classes];
        for (step, &class) in sequence.iter().enumerate() {
            data[step * classes + class] = 1.0;
        }
        Tensor::from_data(&[1usize, timesteps, classes], data)
    }

    #[test]
    fn ctc_decode_collapses_repeats_and_keeps_character_boxes() {
        let chars: Vec<String> = ["", "a", "b", " ", "c", "d"]
            .iter()
            .map(|label| label.to_string())
            .collect();
        let (timesteps, classes) = (8, 6);
        let output = score_tensor(timesteps, classes, &[0, 1, 1, 0, 2, 3, 4, 0]);
        let line = ctc_decode(&output, 0, timesteps, classes, &chars, 1.0, 80, 20);
        assert_eq!(line.text, "ab c");
        assert_eq!(line.chars.len(), line.text.chars().count());
        // "a" covers steps 1..3 of 8 across an 80 px line.
        assert_eq!((line.chars[0].left, line.chars[0].right), (10, 30));
        assert_eq!((line.chars[0].top, line.chars[0].bottom), (0, 20));
        // A repeated class emits once; the blank splits b from the space.
        assert_eq!((line.chars[1].left, line.chars[1].right), (40, 50));
        assert_eq!((line.chars[2].left, line.chars[2].right), (50, 60));
        assert_eq!((line.chars[3].left, line.chars[3].right), (60, 70));

        // Padded to twice its width, the line fills half the timesteps, which
        // still map onto its own 40 px rather than squeezing into 20.
        let padded = ctc_decode(&output, 0, timesteps, classes, &chars, 0.5, 40, 20);
        assert_eq!((padded.chars[0].left, padded.chars[0].right), (10, 30));
    }

    #[test]
    fn ctc_decode_uses_the_bundled_dictionary_labels() {
        let mut chars = vec![String::new()];
        chars.extend(RECOGNITION_DICT.lines().map(str::to_string));
        chars.push(" ".to_string());
        let classes = chars.len();
        let sequence = [0usize, 1, 0, 2, 3, 0];
        let output = score_tensor(sequence.len(), classes, &sequence);
        let line = ctc_decode(&output, 0, sequence.len(), classes, &chars, 1.0, 100, 20);
        let expected = format!("{}{}{}", chars[1], chars[2], chars[3]);
        assert_eq!(line.text, expected);
        assert_eq!(line.chars.len(), expected.chars().count());
    }

    #[test]
    fn the_bundled_dictionary_matches_the_recognizer_alphabet() {
        let mut chars = vec![String::new()];
        chars.extend(RECOGNITION_DICT.lines().map(str::to_string));
        chars.push(" ".to_string());
        assert_eq!(chars.len(), 6906, "blank + 6904 labels + space");
        assert_eq!(chars.first().map(String::as_str), Some(""));
        assert_eq!(chars.last().map(String::as_str), Some(" "));
        assert!(
            chars
                .iter()
                .skip(1)
                .take(6904)
                .all(|label| !label.is_empty()),
            "no empty dictionary entry"
        );
    }

    #[test]
    fn lines_too_short_for_any_target_skip_recognition() {
        assert!(line_may_hold_target((0, 0, 120, 20)));
        assert!(!line_may_hold_target((0, 0, 50, 20)));
        assert!(!line_may_hold_target((0, 0, 0, 20)));
    }

    /// Paint a 40x12 glyph strip of two tones at `origin`.
    fn paint_test_line(frame: &mut [u8], frame_width: u32, origin: (u32, u32), ink: u8) {
        for y in 0..12u32 {
            for x in 0..40u32 {
                let value = if (x / 4 + y / 3) % 2 == 0 {
                    ink
                } else {
                    ink / 3
                };
                let index = (((origin.1 + y) * frame_width + origin.0 + x) * 3) as usize;
                frame[index] = value;
                frame[index + 1] = value;
                frame[index + 2] = value;
            }
        }
    }

    /// A 400x60 white frame holding twelve black glyph rectangles, or one of
    /// them drawn as an outline when `outline_at` names it.
    fn glyph_row(outline_at: Option<usize>) -> Vec<u8> {
        let width = 400u32;
        let height = 60u32;
        let mut frame = vec![255u8; (width * height * 3) as usize];
        for glyph in 0..12usize {
            let glyph_left = 20 + 25 * glyph as u32;
            for y in 20..40u32 {
                for x in glyph_left..glyph_left + 10 {
                    let ink = if outline_at == Some(glyph) {
                        let local_x = x - glyph_left;
                        let local_y = y - 20;
                        local_x < 3 || local_x >= 7 || local_y < 3 || local_y >= 17
                    } else {
                        true
                    };
                    if ink {
                        let index = ((y * width + x) * 3) as usize;
                        frame[index] = 0;
                        frame[index + 1] = 0;
                        frame[index + 2] = 0;
                    }
                }
            }
        }
        frame
    }

    #[test]
    fn a_line_thumb_follows_content_not_position() {
        let width = 200u32;
        let height = 60u32;
        let empty = vec![0u8; (width * height * 3) as usize];

        let mut first = empty.clone();
        paint_test_line(&mut first, width, (10, 5), 220);
        let mut shifted = empty.clone();
        paint_test_line(&mut shifted, width, (110, 30), 220);
        let mut different = empty.clone();
        paint_test_line(&mut different, width, (10, 5), 60);

        let key = |frame: &[u8], origin: (i32, i32)| {
            line_thumb(
                frame,
                width,
                height,
                (origin.0, origin.1, origin.0 + 40, origin.1 + 12),
            )
        };
        assert!(
            thumbs_match(&key(&first, (10, 5)), &key(&shifted, (110, 30))),
            "the same pixels at a new offset must reuse the cached line"
        );
        assert!(
            !thumbs_match(&key(&first, (10, 5)), &key(&different, (10, 5))),
            "different text pixels must not reuse a cached line"
        );
    }

    #[test]
    fn a_line_thumb_matches_through_a_jittered_box() {
        let frame = glyph_row(None);
        let a = line_thumb(&frame, 400, 60, (15, 15, 330, 45));
        let b = line_thumb(&frame, 400, 60, (16, 14, 332, 46));
        assert!(
            thumbs_match(&a, &b),
            "a detector box that moved a pixel or two must still match"
        );
    }

    #[test]
    fn a_line_thumb_rejects_a_changed_character() {
        let a = line_thumb(&glyph_row(None), 400, 60, (15, 15, 330, 45));
        let b = line_thumb(&glyph_row(Some(5)), 400, 60, (15, 15, 330, 45));
        assert!(
            !thumbs_match(&a, &b),
            "one changed character must not reuse a cached line"
        );
    }

    #[test]
    fn a_line_thumb_rejects_a_different_width() {
        let frame = glyph_row(None);
        let a = line_thumb(&frame, 400, 60, (15, 15, 330, 45));
        let b = line_thumb(&frame, 400, 60, (15, 15, 345, 45));
        assert!(
            !thumbs_match(&a, &b),
            "a much wider box must not reuse a cached line"
        );
    }

    #[test]
    fn a_line_is_reused_only_after_two_reads_agree_it_holds_nothing() {
        let thumb = line_thumb(&glyph_row(None), 400, 60, (15, 15, 330, 45));
        let mut cache = LineCache::default();
        assert!(!cache.settled_empty(&thumb));
        cache.record(thumb.clone(), false);
        assert!(
            !cache.settled_empty(&thumb),
            "one read is not enough to skip the next"
        );
        cache.record(thumb.clone(), false);
        assert!(cache.settled_empty(&thumb));
        let changed = line_thumb(&glyph_row(Some(5)), 400, 60, (15, 15, 330, 45));
        assert!(
            !cache.settled_empty(&changed),
            "a changed character must be read again"
        );
    }

    #[test]
    fn a_line_once_read_with_a_match_is_always_read_again() {
        let thumb = line_thumb(&glyph_row(None), 400, 60, (15, 15, 330, 45));
        let mut cache = LineCache::default();
        cache.record(thumb.clone(), false);
        cache.record(thumb.clone(), true);
        for _ in 0..4 {
            cache.record(thumb.clone(), false);
        }
        assert!(
            !cache.settled_empty(&thumb),
            "later misreads must not silence a value that was found"
        );
    }

    fn text_rect(left: f64, top: f64, right: f64, bottom: f64) -> RedactionRect {
        RedactionRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn strong(rect: RedactionRect) -> TextMatch {
        TextMatch { rect, weak: false }
    }

    #[test]
    fn a_weak_match_read_on_one_sample_only_is_not_masked() {
        let rect = text_rect(0.10, 0.40, 0.30, 0.45);
        let weak = |time| TextDetection {
            time,
            rect,
            weak: true,
        };
        assert!(!text_track(vec![weak(0.0)]).corroborated());
        assert!(text_track(vec![weak(0.0), weak(0.5)]).corroborated());
        assert!(text_track(vec![text_detection(0.0, rect)]).corroborated());
    }

    fn text_detection(time: f64, rect: RedactionRect) -> TextDetection {
        TextDetection {
            time,
            rect,
            weak: false,
        }
    }

    fn text_track(detections: Vec<TextDetection>) -> TextTrack {
        TextTrack {
            detections,
            last_miss: None,
        }
    }

    fn covers(outer: RedactionRect, inner: RedactionRect) -> bool {
        outer.left <= inner.left + 1e-9
            && outer.top <= inner.top + 1e-9
            && outer.right >= inner.right - 1e-9
            && outer.bottom >= inner.bottom - 1e-9
    }

    #[test]
    fn prediction_links_scrolling_text_one_and_a_half_its_size() {
        let side = 0.2;
        let first = text_rect(0.10, 0.40, 0.10 + side, 0.45);
        let second = text_rect(
            first.left + 1.5 * side,
            first.top,
            first.right + 1.5 * side,
            first.bottom,
        );
        let scrolling = text_track(vec![
            text_detection(0.0, first),
            text_detection(0.5, second),
        ]);
        let predicted = scrolling.predict(1.0, None);
        let third = text_rect(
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
    fn a_scrolling_prediction_rides_the_measured_scroll() {
        let steps: Vec<_> = std::iter::once(super::super::motion::MotionStep::default())
            .chain(std::iter::repeat(super::super::motion::MotionStep {
                shift: (0.0, -0.01),
                region: None,
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            }))
            .take(60)
            .collect();
        let motion = super::super::motion::ScrollMotion::from_steps(1.0 / 60.0, steps);
        // A single detection: only the measured scroll says where the value
        // went, while the stale box sits where the next line has arrived.
        let track = text_track(vec![text_detection(0.0, text_rect(0.10, 0.40, 0.30, 0.45))]);
        let predicted = track.predict(0.5, Some(&motion));
        assert!((predicted.top - 0.10).abs() < 1e-6, "{predicted:?}");
        let stale = track.predict(0.5, None);
        assert!((stale.top - 0.40).abs() < 1e-9, "{stale:?}");
    }

    #[test]
    fn sub_spans_cover_both_endpoints_and_stay_ordered() {
        let first = text_detection(0.0, text_rect(0.10, 0.40, 0.30, 0.45));
        let second = text_detection(0.5, text_rect(0.50, 0.40, 0.70, 0.45));
        let scrolling = text_track(vec![first, second]);
        let mut span_count = 0;
        let frame_step = 1.0 / TEXT_CLIP_FPS;
        let spans = track_spans(
            &scrolling,
            2.0,
            None,
            frame_step,
            1280,
            800,
            &mut span_count,
        )
        .unwrap();
        assert!(!spans.is_empty());
        for span in &spans {
            assert!(span.start < span.end);
            assert!(span.start >= 0.0 && span.end <= 2.0);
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
        assert!(covers(at(0.0).rect, first.rect));
        // The second detection's own frame starts at its sample time.
        assert!(covers(at(0.5).rect, second.rect));
    }

    #[test]
    fn a_text_span_riding_past_an_edge_is_trimmed_to_the_frame() {
        let mut span_count = 0;
        let mut spans = Vec::new();
        push_subspan(
            &mut spans,
            0.0,
            1.0,
            text_rect(-0.2, -0.0075, 0.4, 1.0287),
            2.0,
            &mut span_count,
        )
        .unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].rect, text_rect(0.0, 0.0, 0.4, 1.0));

        // Nothing of the value is left on screen, so no span is stored.
        push_subspan(
            &mut spans,
            1.0,
            2.0,
            text_rect(0.5, -0.4, 0.9, -0.1),
            2.0,
            &mut span_count,
        )
        .unwrap();
        assert_eq!(spans.len(), 1);
    }

    #[test]
    fn a_run_ending_its_line_reaches_past_the_line_box_edge() {
        // A 24 px line pads by round(0.6 * 24) = 14 px, more than the default.
        let bounds = (100, 100, 300, 124);
        let matched = CachedMatch {
            left: 40,
            top: 0,
            right: 90,
            bottom: 24,
            starts_line: false,
            ends_line: true,
            weak: false,
        };
        let rect = place_match(bounds, &matched, 1280, 800).expect("a placed match");
        // The run's end reaches the line box's right edge plus the 5 px margin,
        // not 90 + 14 px: the box itself stops inside the laid-out glyphs.
        assert!((rect.right - 305.0 / 1280.0).abs() < 1e-9, "{rect:?}");
        // Its start keeps the 14 px pad: 100 + 40 - 14.
        assert!((rect.left - 126.0 / 1280.0).abs() < 1e-9, "{rect:?}");
    }

    #[test]
    fn a_static_text_keeps_one_static_span() {
        let rect = text_rect(0.10, 0.40, 0.30, 0.45);
        let still = text_track(vec![
            text_detection(0.0, rect),
            text_detection(0.5, rect),
            text_detection(1.0, rect),
        ]);
        let mut span_count = 0;
        let frame_step = 1.0 / TEXT_CLIP_FPS;
        let spans = track_spans(&still, 2.0, None, frame_step, 1280, 800, &mut span_count).unwrap();
        assert_eq!(spans.len(), 1, "an unchanged value is one continuous span");
        // The one rigid box is the detection grown by the constant margin on
        // every side, centred where the detection was.
        assert!(covers(spans[0].rect, rect));
        let (mask_x, mask_y) = rect_center(spans[0].rect);
        let (value_x, value_y) = rect_center(rect);
        assert!((mask_x - value_x).abs() < 1e-9 && (mask_y - value_y).abs() < 1e-9);
        let rigid_width = (rect.right - rect.left) + 2.0 * MARGIN_PX / 1280.0;
        let rigid_height = (rect.bottom - rect.top) + 2.0 * MARGIN_PX / 800.0;
        assert!(((spans[0].rect.right - spans[0].rect.left) - rigid_width).abs() < 1e-9);
        assert!(((spans[0].rect.bottom - spans[0].rect.top) - rigid_height).abs() < 1e-9);
        assert!((spans[0].start - 0.0).abs() < 1e-9);
        // The still tail ends one sample after the last detection, plus the
        // one-frame margin that keeps the boundary frame covered.
        assert!((spans[0].end - (1.5 + frame_step)).abs() < 1e-9);
    }

    #[test]
    fn a_track_extrapolates_one_sample_past_its_ends() {
        let first = text_detection(1.0, text_rect(0.10, 0.40, 0.30, 0.45));
        let second = text_detection(1.5, text_rect(0.20, 0.40, 0.40, 0.45));
        let scrolling = text_track(vec![first, second]);
        let mut span_count = 0;
        let frame_step = 1.0 / TEXT_CLIP_FPS;
        let spans = track_spans(
            &scrolling,
            3.0,
            None,
            frame_step,
            1280,
            800,
            &mut span_count,
        )
        .unwrap();
        let lead = spans.first().expect("a lead span");
        assert!((lead.start - (0.5 - frame_step)).abs() < 1e-9);
        assert!(
            lead.rect.left < first.rect.left,
            "the lead extrapolates against the velocity"
        );
        let tail = spans.last().expect("a tail span");
        assert!((tail.end - (2.0 + frame_step)).abs() < 1e-9);
        assert!(
            tail.rect.right > second.rect.right,
            "the tail extrapolates with the velocity"
        );
    }

    #[test]
    fn a_track_alive_at_the_end_holds_its_rect_to_the_duration() {
        // A page still measured as moving keeps the tail at two sample
        // intervals, which stops short of the recording's last frame.
        let steps: Vec<_> = std::iter::once(super::super::motion::MotionStep::default())
            .chain(std::iter::repeat(super::super::motion::MotionStep {
                shift: (0.0, 0.0),
                region: Some(text_rect(0.0, 0.0, 1.0, 1.0)),
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            }))
            .take(360)
            .collect();
        let motion = super::super::motion::ScrollMotion::from_steps(1.0 / 60.0, steps);
        let rect = text_rect(0.10, 0.40, 0.30, 0.45);
        let alive = text_track(vec![text_detection(4.7, rect)]);
        let mut span_count = 0;
        let spans = track_spans(
            &alive,
            5.0,
            Some(&motion),
            1.0 / 60.0,
            1280,
            800,
            &mut span_count,
        )
        .unwrap();
        let tail = spans.last().expect("a tail span");
        assert!((tail.end - 5.0).abs() < 1e-9, "{tail:?}");
        assert!(covers(tail.rect, rect));
    }

    #[test]
    fn a_track_missed_after_its_last_detection_is_not_held_to_the_end() {
        let steps: Vec<_> = std::iter::once(super::super::motion::MotionStep::default())
            .chain(std::iter::repeat(super::super::motion::MotionStep {
                shift: (0.0, 0.0),
                region: Some(text_rect(0.0, 0.0, 1.0, 1.0)),
                viewport: None,
                page_view: None,
                confidence: 0.9,
                cut: false,
                moving: true,
                still_seconds: 0.0,
            }))
            .take(360)
            .collect();
        let motion = super::super::motion::ScrollMotion::from_steps(1.0 / 60.0, steps);
        let mut missed = text_track(vec![text_detection(4.7, text_rect(0.10, 0.40, 0.30, 0.45))]);
        missed.last_miss = Some(4.8);
        let mut span_count = 0;
        let spans = track_spans(
            &missed,
            5.0,
            Some(&motion),
            1.0 / 60.0,
            1280,
            800,
            &mut span_count,
        )
        .unwrap();
        let tail = spans.last().expect("a tail span");
        assert!(tail.end < 4.95, "a missed value must not be held: {tail:?}");
    }

    #[test]
    fn a_moved_text_keeps_one_track_and_a_far_one_starts_another() {
        let mut tracks = vec![text_track(vec![
            text_detection(0.0, text_rect(0.10, 0.40, 0.30, 0.45)),
            text_detection(0.5, text_rect(0.35, 0.40, 0.55, 0.45)),
        ])];
        update_tracks(
            &mut tracks,
            &[strong(text_rect(0.60, 0.40, 0.80, 0.45))],
            1.0,
            None,
        );
        assert_eq!(tracks.len(), 1, "the predicted value continues the track");
        assert_eq!(tracks[0].detections.len(), 3);

        let mut separate = vec![text_track(vec![text_detection(
            0.0,
            text_rect(0.10, 0.10, 0.30, 0.20),
        )])];
        update_tracks(
            &mut separate,
            &[strong(text_rect(0.70, 0.70, 0.90, 0.80))],
            0.5,
            None,
        );
        assert_eq!(separate.len(), 2, "a distant value starts its own track");
    }

    #[test]
    fn an_expired_track_is_held_then_finalizes_into_a_mask() {
        let mut tracks = vec![text_track(vec![text_detection(
            0.0,
            text_rect(0.10, 0.40, 0.30, 0.45),
        )])];
        let mut pending = Vec::new();
        let retired = finalize_expired_tracks(&mut tracks, 1.5, &mut pending);
        assert_eq!(retired, 1);
        assert!(tracks.is_empty());
        assert_eq!(pending.len(), 1, "the retired track is held for merging");
        let mut masks = Vec::new();
        let mut span_count = 0;
        finalize_all_tracks(
            &mut pending,
            &mut tracks,
            2.0,
            None,
            1.0 / 60.0,
            1280,
            800,
            &mut masks,
            &mut span_count,
        )
        .unwrap();
        assert!(pending.is_empty());
        assert_eq!(masks.len(), 1);
        assert_eq!(masks[0].kind, RedactionKind::Text);
        assert!(!masks[0].spans.is_empty());
    }

    #[test]
    fn tracks_for_the_same_value_merge_before_they_become_masks() {
        let earlier = text_track(vec![text_detection(0.0, text_rect(0.10, 0.40, 0.30, 0.45))]);
        let later = text_track(vec![
            text_detection(0.05, text_rect(0.10, 0.401, 0.30, 0.449)),
            text_detection(0.10, text_rect(0.10, 0.402, 0.30, 0.450)),
        ]);
        let merged = merge_duplicate_tracks(vec![earlier, later], None);
        assert_eq!(merged.len(), 1, "one value must not keep two tracks");
        assert_eq!(merged[0].detections.len(), 3);
    }

    #[test]
    fn tracks_at_different_page_positions_stay_separate() {
        let value = text_track(vec![text_detection(0.0, text_rect(0.10, 0.40, 0.30, 0.45))]);
        let other = text_track(vec![text_detection(0.0, text_rect(0.10, 0.80, 0.30, 0.85))]);
        let merged = merge_duplicate_tracks(vec![value, other], None);
        assert_eq!(merged.len(), 2, "different values keep their own tracks");
    }

    #[test]
    fn a_mask_covered_by_another_is_dropped() {
        let big = RedactionMask {
            kind: RedactionKind::Text,
            spans: vec![
                RedactionSpan {
                    start: 0.0,
                    end: 1.0,
                    rect: text_rect(0.10, 0.40, 0.50, 0.50),
                },
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: text_rect(0.10, 0.38, 0.50, 0.48),
                },
            ],
        };
        let small = RedactionMask {
            kind: RedactionKind::Text,
            spans: vec![
                RedactionSpan {
                    start: 0.0,
                    end: 1.0,
                    rect: text_rect(0.20, 0.42, 0.40, 0.48),
                },
                RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: text_rect(0.20, 0.40, 0.40, 0.46),
                },
            ],
        };
        let mut masks = vec![small, big];
        let kept = drop_redundant_text_masks(&mut masks);
        assert_eq!(masks.len(), 1);
        assert_eq!(kept, vec![1], "the contained mask is dropped");
    }

    #[test]
    fn masks_that_cover_different_boxes_are_both_kept() {
        let left = RedactionMask {
            kind: RedactionKind::Text,
            spans: vec![RedactionSpan {
                start: 0.0,
                end: 1.0,
                rect: text_rect(0.10, 0.40, 0.20, 0.45),
            }],
        };
        let right = RedactionMask {
            kind: RedactionKind::Text,
            spans: vec![RedactionSpan {
                start: 0.0,
                end: 1.0,
                rect: text_rect(0.30, 0.40, 0.40, 0.45),
            }],
        };
        let mut masks = vec![left, right];
        let kept = drop_redundant_text_masks(&mut masks);
        assert_eq!(masks.len(), 2);
        assert_eq!(kept, vec![0, 1]);
    }

    /// A stable fingerprint of the masks a scan produces, for comparing one
    /// build's result with another's: `(masks, spans, rounded coordinates)`.
    fn mask_fingerprint(masks: &[RedactionMask]) -> (usize, usize, u64) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut spans = 0usize;
        for mask in masks {
            for span in &mask.spans {
                spans += 1;
                for value in [
                    span.start,
                    span.end,
                    span.rect.left,
                    span.rect.top,
                    span.rect.right,
                    span.rect.bottom,
                ] {
                    ((value * 1000.0).round() as i64).hash(&mut hasher);
                }
            }
        }
        (masks.len(), spans, hasher.finish())
    }

    /// Measure the text pass alone on the validation clip, serial first and
    /// then with the frame pool, printing both breakdowns and the mask count.
    /// The clip holds no private text, so both runs must produce no masks.
    /// The clip comes from `APEXSHOT_REDACT_CLIP`; unset, the test prints a
    /// hint and returns.
    /// `APEXSHOT_REDACT_CLIP=<clip> cargo test --release --lib text_scan::tests::measure_text_only_on_clip -- --ignored --nocapture`
    #[test]
    #[ignore = "measures the text pass on a local clip"]
    fn measure_text_only_on_clip() {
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

        let run = |workers: &str| -> (f64, usize) {
            std::env::set_var(TEXT_WORKERS_ENV, workers);
            let started = Instant::now();
            let masks = scan_text(clip, duration, &cancel, None, None, false, |_, _, _| {})
                .expect("scan the measurement clip");
            let elapsed = started.elapsed().as_secs_f64();
            std::env::remove_var(TEXT_WORKERS_ENV);
            let (masks, spans, fingerprint) = mask_fingerprint(&masks);
            eprintln!(
                "[measure] {workers} worker(s): {elapsed:.2}s for {duration:.3}s of video: \
                 {masks} masks, {spans} spans, fingerprint {fingerprint}"
            );
            (elapsed, masks)
        };

        let (serial, serial_masks) = run("1");
        let (pipelined, pipelined_masks) = run(&MAX_TEXT_WORKERS.to_string());
        eprintln!("[measure] serial {serial:.2}s vs pipelined {pipelined:.2}s");
        assert_eq!(serial_masks, 0, "the clip has no private text to mask");
        assert_eq!(pipelined_masks, 0, "the clip has no private text to mask");
    }

    /// Edit distance between two normalized values, so recognition that
    /// corrupts a character or two still counts as masking the value.
    fn levenshtein(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        let mut previous: Vec<usize> = (0..=b.len()).collect();
        let mut current = vec![0usize; b.len() + 1];
        for (i, left) in a.iter().enumerate() {
            current[0] = i + 1;
            for (j, right) in b.iter().enumerate() {
                let substitution = previous[j] + usize::from(left != right);
                current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(substitution);
            }
            std::mem::swap(&mut previous, &mut current);
        }
        previous[b.len()]
    }

    /// Characters that may differ between a value and a span the matcher
    /// found over it: two, or a fifth of the value, whichever is larger.
    fn tolerant_distance(wanted: &str) -> usize {
        (wanted.chars().count() * 2).div_ceil(10).max(2)
    }

    /// The harness comparison's normalization: drop separators, lowercase.
    fn normalize_private_value(value: &str) -> String {
        value
            .chars()
            .filter(|c| {
                !c.is_whitespace() && *c != '-' && *c != '_' && *c != '(' && *c != ')' && *c != '.'
            })
            .flat_map(|c| c.to_lowercase())
            .collect()
    }

    fn text_span(text: &str, range: Range<usize>) -> String {
        text.chars()
            .skip(range.start)
            .take(range.end.saturating_sub(range.start))
            .collect()
    }

    /// Render one 1280x800 ground-truth frame with the given lines. The first
    /// line is the screen title; the rest are ordinary rows at `size` pixels.
    fn render_ground_truth_frame(path: &Path, theme: &str, size: f64, lines: &[String]) {
        use gtk4::{cairo, pango};

        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1280, 800)
            .expect("create the ground-truth surface");
        let light = theme == "light";
        {
            let cr = cairo::Context::new(&surface).expect("create the ground-truth context");
            if light {
                cr.set_source_rgb(1.0, 1.0, 1.0);
            } else {
                cr.set_source_rgb(30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0);
            }
            cr.paint().expect("paint the ground-truth background");
            if light {
                cr.set_source_rgb(0.12, 0.12, 0.12);
            } else {
                cr.set_source_rgb(0.90, 0.90, 0.90);
            }
            let context = pangocairo::functions::create_context(&cr);
            let mut y = 96.0;
            for (index, line) in lines.iter().enumerate() {
                let point_size = if index == 0 { size * 1.5 } else { size };
                let layout = pango::Layout::new(&context);
                let mut description = pango::FontDescription::new();
                description.set_family("Sans");
                description.set_absolute_size(point_size * f64::from(pango::SCALE));
                if index == 0 {
                    description.set_weight(pango::Weight::Bold);
                }
                layout.set_font_description(Some(&description));
                layout.set_text(line);
                cr.move_to(80.0, y);
                pangocairo::functions::show_layout(&cr, &layout);
                y += if index == 0 { size * 2.4 } else { size * 2.0 };
            }
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let (width, height) = (surface.width() as u32, surface.height() as u32);
        let image = {
            let data = surface.data().expect("read the ground-truth surface");
            crate::capture::editor::render::cairo_argb_to_rgba_image(width, height, stride, &data)
        };
        image.save(path).expect("write the ground-truth PNG");
    }

    /// Render the synthetic private-text ground-truth set and its manifest
    /// into `APEXSHOT_REDACT_GT_DIR`: 68 scored rows (one private value per
    /// frame), two `bare-password` rows, and seven clip frames whose value
    /// column is empty. Values are fixed, frames are 1280x800, and every kind
    /// spans a light and a dark theme and 11, 13, 16 and 20 px "Sans" text, so
    /// a rerun reproduces the same set. Ignored because it writes files; when
    /// `APEXSHOT_REDACT_GT_DIR` is unset it prints a hint and returns. Run
    /// with:
    /// `APEXSHOT_REDACT_GT_DIR=<dir> cargo test --release --lib generate_ground_truth_set -- --ignored --nocapture`
    #[test]
    #[ignore = "writes the rendered ground-truth frames and manifest"]
    fn generate_ground_truth_set() {
        let Some(directory) = ground_truth_dir() else {
            return;
        };
        std::fs::create_dir_all(&directory).expect("create the ground-truth directory");

        // One fixed value per scored row, grouped by kind. The order is stable
        // so the theme and size cycles below reproduce the same files.
        let rows: &[(&str, &str, &str)] = &[
            ("email", "Email", "jane.doe@example.com"),
            ("email", "Email", "alex.smith+tag@example.co.uk"),
            ("email", "Email", "maria.garcia@example.org"),
            ("email", "Email", "sam.wilson@example.net"),
            ("email", "Email", "priya.patel@example.io"),
            ("email", "Email", "leo.martin@example.dev"),
            ("email", "Email", "hana.sato@example.com"),
            ("email", "Email", "noah.brown@example.edu"),
            ("phone", "Phone", "+44 20 7946 0958"),
            ("phone", "Phone", "+49 30 123456"),
            ("phone", "Phone", "+33 1 42 68 53 00"),
            ("phone", "Phone", "+41 44 668 18 00"),
            ("phone", "Phone", "(415) 555-0132"),
            ("phone", "Phone", "(212) 555-0177"),
            ("phone", "Phone", "(650) 555-0199"),
            ("phone", "Phone", "305-555-0148"),
            ("card", "Card", "4111 1111 1111 1111"),
            ("card", "Card", "5555 5555 5555 4444"),
            ("card", "Card", "3782 822463 10005"),
            ("card", "Card", "6011 1111 1111 1117"),
            ("card", "Card", "4242 4242 4242 4242"),
            ("card", "Card", "4000 0566 5566 5556"),
            ("card", "Card", "4012 8888 8888 1881"),
            ("card", "Card", "5105 1051 0510 5100"),
            ("iban", "IBAN", "GB82 WEST 1234 5698 7654 32"),
            ("iban", "IBAN", "DE89 3704 0044 0532 0130 00"),
            ("iban", "IBAN", "FR14 2004 1010 0505 0001 3M02 606"),
            ("iban", "IBAN", "NL91 ABNA 0417 1643 00"),
            ("iban", "IBAN", "ES91 2100 0418 4502 0005 1332"),
            ("iban", "IBAN", "IT60 X054 2811 1010 0000 0123 456"),
            ("iban", "IBAN", "CH93 0076 2011 6238 5295 7"),
            ("ipv4", "Server", "192.168.1.20"),
            ("ipv4", "Server", "10.0.0.42"),
            ("ipv4", "Server", "172.16.5.9"),
            ("ipv4", "Server", "203.0.113.77"),
            ("ipv4", "Server", "198.51.100.6"),
            ("ipv4", "Server", "192.0.2.146"),
            ("ipv4", "Server", "10.20.30.40"),
            ("ipv6", "Address", "2001:db8:85a3:0:0:8a2e:370:7334"),
            ("ipv6", "Address", "fe80:0:0:0:1c2b:3d4e:5f60:7a8b"),
            ("ipv6", "Address", "2001:db8:0:0:0:ff00:42:8329"),
            ("ipv6", "Address", "2001:4860:4860:0:0:0:0:8888"),
            ("ipv6", "Address", "fd00:0:0:0:0:0:dead:beef"),
            ("ipv6", "Address", "fe80:0:0:0:0:0:0:1"),
            ("ipv6", "Address", "2001:db8:0:0:0:1:2:3"),
            ("api-key", "API key", "ghp_0123456789abcdefghijABCDEFGHIJ"),
            ("api-key", "API key", "sk_live_0123456789abcdefABCDEF"),
            ("api-key", "API key", "sk_test_0123456789abcdefABCDEF"),
            ("api-key", "API key", "AKIAIOSFODNN7EXAMPLE"),
            ("api-key", "API key", "glpat-0123456789abcdefghij"),
            ("api-key", "API key", "xoxb-123456789012-123456789012-abcdefghijklmnop"),
            ("api-key", "API key", "AIzaSyDdI0hCZtE6vySjMm-WEfRq3CPzqKqqsHI"),
            ("api-key", "API key", "pk_live_0123456789abcdefABCDEF"),
            ("jwt", "Token", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123XYZ"),
            ("jwt", "Token", "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJleGFtcGxlIn0.c2lnbmF0dXJlVGVzdA"),
            ("jwt", "Token", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc1"),
            (
                "jwt",
                "Token",
                "eyJhbGciOiJIUzUxMiJ9.eyJzY29wZSI6InJlYWQifQ.sflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            ),
            (
                "jwt",
                "Token",
                "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            ),
            ("jwt", "Token", "eyJhbGciOiJub25lIn0.eyJhZG1pbiI6dHJ1ZX0.abc123"),
            ("jwt", "Token", "eyJpc3MiOiJleGFtcGxlIn0.eyJhdWQiOiJ4In0.sigA1"),
            ("labelled-password", "Password", "hunter2!x"),
            ("labelled-password", "Password", "correct-horse-9"),
            ("labelled-password", "Password", "Tr0ub4dor&3"),
            ("labelled-password", "Password", "s3cret-Pass"),
            ("labelled-password", "Password", "P@ssw0rd-2026"),
            ("labelled-password", "Password", "n7Kq2mPz!"),
            ("labelled-password", "Password", "blueOrchid#42"),
            ("labelled-password", "Password", "Fx9-Lunar-77"),
        ];

        let sizes = [11.0, 13.0, 16.0, 20.0];
        // Blocks of four rows share a theme, so each kind covers both themes
        // and all four sizes rather than pairing one theme with two sizes.
        let theme_at = |index: usize| {
            if (index / 4) % 2 == 0 {
                "light"
            } else {
                "dark"
            }
        };
        let mut manifest = String::from("# path\tkind\tvalue\n");

        for (index, (kind, label, value)) in rows.iter().enumerate() {
            let theme = theme_at(index);
            let size = sizes[index % sizes.len()];
            let file = format!("{kind}-{index:02}-{}-{theme}.png", size as u32);
            let path = directory.join(file);
            let mut lines: Vec<String> = [
                "Settings",
                "Account",
                "Privacy",
                "Notifications",
                "Version 4.1.2",
                "Updated 12 November 2026",
            ]
            .iter()
            .map(|line| (*line).to_string())
            .collect();
            if label.is_empty() {
                lines.push((*value).to_string());
            } else {
                lines.push(format!("{label}: {value}"));
            }
            render_ground_truth_frame(&path, theme, size, &lines);
            manifest.push_str(&format!("{}\t{kind}\t{value}\n", path.display()));
        }

        // Two passwords with no label: the matchers cannot tell them from an
        // ordinary word, so they are expected misses and stay out of the
        // recall denominator.
        for (offset, value) in ["x7Kq9mPz!", "Vb3-Night-Owl"].iter().enumerate() {
            let index = rows.len() + offset;
            let theme = theme_at(index);
            let size = sizes[index % sizes.len()];
            let file = format!("bare-password-{index:02}-{}-{theme}.png", size as u32);
            let path = directory.join(file);
            let lines: Vec<String> = ["Settings", "Account", "Version 4.1.2", *value]
                .iter()
                .map(|line| (*line).to_string())
                .collect();
            render_ground_truth_frame(&path, theme, size, &lines);
            manifest.push_str(&format!("{}\tbare-password\t{value}\n", path.display()));
        }

        // Seven clip frames with no private text: menus, plain sentences, a
        // version number and a time. Any span found on one is a false positive.
        let clip_lines = [
            "Settings",
            "Account",
            "Privacy",
            "Notifications",
            "Connected devices",
            "Automatic updates are on",
            "Version 4.1.2",
            "Last synced at 10:45",
            "Language: English",
            "Region: Europe",
        ];
        for offset in 0..7 {
            let index = rows.len() + 2 + offset;
            let theme = theme_at(index);
            let size = sizes[index % sizes.len()];
            let file = format!("clip-{index:02}-{}-{theme}.png", size as u32);
            let path = directory.join(file);
            let lines: Vec<String> = clip_lines.iter().map(|line| (*line).to_string()).collect();
            render_ground_truth_frame(&path, theme, size, &lines);
            manifest.push_str(&format!("{}\tclip\t\n", path.display()));
        }

        let manifest_path = directory.join("manifest.tsv");
        std::fs::write(&manifest_path, manifest).expect("write the ground-truth manifest");
        eprintln!(
            "[gt] wrote {} frames and {} to {}",
            rows.len() + 2 + 7,
            manifest_path.display(),
            directory.display()
        );
    }

    /// Ground-truth recall over the synthetic set, scored with the app's own
    /// matchers: 68 scored rows (the two bare-password rows carry no label and
    /// are expected misses) and 7 clip frames (no private text, so any span
    /// there is a false positive). Rows score exact and tolerant recall: a row
    /// counts as found when a span's normalized text equals the value, and
    /// tolerantly when it is within `max(2, ceil(0.2 * len))` edits of it,
    /// since recognition can corrupt a character and still mask the value. The
    /// gate is on tolerant recall. Ignored because it needs the rendered
    /// frames. `APEXSHOT_REDACT_GT_DIR` selects the directory holding
    /// `manifest.tsv`; unset, the test prints a hint and returns.
    /// `APEXSHOT_REDACT_GT_DIR=<dir> cargo test --release --lib text_scan::tests::ground_truth_recall -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the local ground-truth manifest and rendered frames"]
    fn ground_truth_recall_on_the_synthetic_set() {
        let Some(directory) = ground_truth_dir() else {
            return;
        };
        let manifest = directory.join("manifest.tsv");
        if !manifest.exists() {
            eprintln!("[gt] manifest missing at {}", manifest.display());
            return;
        }
        let engine = PpOcrEngine::load(None).expect("load the bundled text models");
        let manifest = std::fs::read_to_string(&manifest).expect("read the ground-truth manifest");
        let debug = std::env::var_os("APEXSHOT_REDACT_DEBUG")
            .is_some_and(|value| value != "0" && !value.is_empty());
        // Measurement runs can score several caps in one pass with
        // `APEXSHOT_REDACT_GT_CAPS=1200,1600`; the shipped cap is the default.
        let caps: Vec<usize> = std::env::var("APEXSHOT_REDACT_GT_CAPS")
            .ok()
            .and_then(|value| {
                let caps: Vec<usize> = value
                    .split(',')
                    .filter_map(|cap| cap.trim().parse().ok())
                    .filter(|cap| *cap > 0)
                    .collect();
                (!caps.is_empty()).then_some(caps)
            })
            .unwrap_or_else(|| vec![REC_MAX_WIDTH]);
        let mut found = vec![0usize; caps.len()];
        let mut found_tolerant = vec![0usize; caps.len()];
        let mut total = 0usize;
        let mut clip_frames = 0usize;
        let mut clip_false_positives = vec![0usize; caps.len()];
        let mut misses: Vec<Vec<String>> = vec![Vec::new(); caps.len()];
        let mut tolerant_misses: Vec<Vec<String>> = vec![Vec::new(); caps.len()];
        for row in manifest.lines() {
            if row.trim().is_empty() || row.starts_with('#') {
                continue;
            }
            let mut parts = row.split('\t');
            let path = parts.next().expect("a path column");
            let kind = parts.next().unwrap_or("");
            let value = parts.next().unwrap_or("");
            let image = match image::open(path) {
                Ok(image) => image.to_rgb8(),
                Err(error) => {
                    eprintln!("[gt] skip {path}: {error}");
                    continue;
                }
            };
            let (width, height) = (image.width(), image.height());
            let rgb = image.into_raw();
            let boxes = PpOcrEngine::merge_lines(
                engine
                    .detect(&rgb, width, height)
                    .expect("detect the ground-truth frame"),
            );
            let recognized: Vec<Vec<RecognizedLine>> = caps
                .iter()
                .map(|&cap| {
                    engine
                        .recognize(&rgb, width, height, &boxes, cap)
                        .expect("recognize the ground-truth frame")
                })
                .collect();
            let spans_per_cap: Vec<Vec<String>> = recognized
                .iter()
                .map(|lines| {
                    let mut spans = Vec::new();
                    for line in lines {
                        for (range, _) in find_sensitive_detailed(&line.text) {
                            spans.push(text_span(&line.text, range));
                        }
                    }
                    spans
                })
                .collect();
            let file = path.rsplit('/').next().unwrap_or(path);
            let needed_width = boxes
                .iter()
                .map(|&(left, top, right, bottom)| {
                    let box_width = (right - left).max(0) as usize;
                    let box_height = (bottom - top).max(1) as usize;
                    (REC_HEIGHT as f32 * box_width as f32 / box_height as f32).round() as usize
                })
                .max()
                .unwrap_or(0);
            if value.is_empty() {
                clip_frames += 1;
                for (index, spans) in spans_per_cap.iter().enumerate() {
                    clip_false_positives[index] += spans.len();
                    if !spans.is_empty() {
                        eprintln!(
                            "[gt] clip false positive at cap {} in {path}: {spans:?}",
                            caps[index]
                        );
                    }
                }
                continue;
            }
            // A bare password carries no label, so no matcher can tell it from
            // an ordinary word. These rows are expected to miss and stay out
            // of the recall denominator.
            if kind == "bare-password" {
                continue;
            }
            total += 1;
            let line_texts: Vec<&str> = recognized[0]
                .iter()
                .map(|line| line.text.as_str())
                .filter(|text| !text.is_empty())
                .collect();
            if debug {
                eprintln!(
                    "[gt] row {kind} {file} needed_width={needed_width} lines={line_texts:?}"
                );
            }
            let wanted = normalize_private_value(value);
            let tolerance = tolerant_distance(&wanted);
            for (index, spans) in spans_per_cap.iter().enumerate() {
                if spans
                    .iter()
                    .any(|span| normalize_private_value(span) == wanted)
                {
                    found[index] += 1;
                } else {
                    eprintln!(
                        "[gt] miss cap {} {kind} {file} needed_width={needed_width} \
                         spans={spans:?}",
                        caps[index]
                    );
                    misses[index].push(format!("{kind} {value:?} in {file}"));
                }
                // Recognition may corrupt a character or two in the value and
                // still produce a span over it, which masks it all the same.
                // Score that as found when the span is within the tolerance.
                if spans.iter().any(|span| {
                    let span = normalize_private_value(span);
                    levenshtein(&span, &wanted) <= tolerance
                }) {
                    found_tolerant[index] += 1;
                } else {
                    eprintln!(
                        "[gt] tolerant miss cap {} {kind} {file} allowed={tolerance} \
                         spans={spans:?}",
                        caps[index]
                    );
                    tolerant_misses[index].push(format!("{kind} {value:?} in {file}"));
                }
            }
        }
        for (index, cap) in caps.iter().enumerate() {
            eprintln!(
                "[gt] recall exact {}/{} ({:.1}%), tolerant {}/{} ({:.1}%) at cap {cap}, \
                 clip frames {clip_frames}, clip false positives {}",
                found[index],
                total,
                100.0 * found[index] as f64 / total.max(1) as f64,
                found_tolerant[index],
                total,
                100.0 * found_tolerant[index] as f64 / total.max(1) as f64,
                clip_false_positives[index]
            );
            for miss in &misses[index] {
                eprintln!("[gt] MISS cap {cap} {miss}");
            }
            for miss in &tolerant_misses[index] {
                eprintln!("[gt] TOLERANT MISS cap {cap} {miss}");
            }
        }
        assert!(
            total >= 68,
            "the manifest should hold the 68 scored rows, saw {total}"
        );
        // Score the assertions at the shipped cap; a measurement run may also
        // score others.
        let shipped = caps
            .iter()
            .position(|cap| *cap == REC_MAX_WIDTH)
            .unwrap_or(caps.len() - 1);
        assert_eq!(
            clip_false_positives[shipped], 0,
            "the clip frames hold no private text"
        );
        // Exact equality still cannot credit rows where recognition corrupted
        // a character or two inside the value (`qarcia` for `garcia`, `|` or
        // `j` for `J` in a token), yet the span sits over the value and masks
        // it. The gate scores that tolerant recall; exact recall is printed
        // alongside as the stricter reading.
        assert!(
            found_tolerant[shipped] >= 64,
            "tolerant recall is {}/{} at cap {} (exact {}): below the 64/68 gate",
            found_tolerant[shipped],
            total,
            caps[shipped],
            found[shipped]
        );
    }

    /// Measure a combined face and text scan on the validation clip. Ignored
    /// by default. The clip comes from `APEXSHOT_REDACT_CLIP`; unset, the test
    /// prints a hint and returns.
    /// `APEXSHOT_REDACT_CLIP=<clip> cargo test --release --lib text_scan::tests::measure_combined_on_clip -- --ignored --nocapture`
    #[test]
    #[ignore = "measures the combined scan on a local clip"]
    fn measure_combined_on_clip() {
        use crate::recording::editor::redaction::scan_redactions;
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
        let report = scan_redactions(
            clip,
            duration,
            super::super::ScanTargets {
                faces: true,
                text: true,
            },
            &cancel,
            |_, _, _| {},
        )
        .expect("scan the measurement clip");
        let elapsed = started.elapsed().as_secs_f64();
        let (masks, spans, fingerprint) = mask_fingerprint(&report.masks);
        eprintln!(
            "[measure] combined {elapsed:.2}s for {duration:.3}s of video: {masks} masks, \
             {spans} spans, fingerprint {fingerprint}"
        );
        assert!(
            elapsed <= 45.0,
            "combined scan took {elapsed:.2}s, over the 45 s target"
        );
    }

    /// The scrolling clip directory, provided by
    /// `APEXSHOT_REDACT_TEXT_CLIP_DIR`. It holds `page.png`, `scroll.mp4` and
    /// `truth.tsv`.
    fn text_clip_dir() -> Option<PathBuf> {
        match std::env::var_os("APEXSHOT_REDACT_TEXT_CLIP_DIR") {
            Some(path) => Some(PathBuf::from(path)),
            None => {
                eprintln!(
                    "[text-clip] set APEXSHOT_REDACT_TEXT_CLIP_DIR to the scrolling clip directory"
                );
                None
            }
        }
    }

    const TEXT_PAGE_WIDTH: u32 = 1280;
    const TEXT_PAGE_HEIGHT: u32 = 4000;
    const TEXT_CLIP_WIDTH: u32 = 1280;
    const TEXT_CLIP_HEIGHT: u32 = 800;
    const TEXT_CLIP_FPS: f64 = 60.0;
    const TEXT_CLIP_SECONDS: f64 = 12.0;
    const TEXT_PAGE_MARGIN: f64 = 64.0;
    const TEXT_PAGE_FIRST_LINE: f64 = 48.0;
    const TEXT_PAGE_LINE_STEP: f64 = 96.0;
    const TEXT_PAGE_FONT_SIZE: f64 = 16.0;

    /// The page offset for a clip time, in pixels. Piecewise linear and
    /// clamped to the page: hold at the top, a slow scroll, a short hold, a
    /// fast scroll to the bottom, a hold there, then a slow scroll back up.
    fn text_scroll_offset(time: f64) -> f64 {
        let max = f64::from(TEXT_PAGE_HEIGHT - TEXT_CLIP_HEIGHT);
        let offset = if time < 2.0 {
            0.0
        } else if time < 5.0 {
            300.0 * (time - 2.0)
        } else if time < 6.0 {
            900.0
        } else if time < 8.0 {
            900.0 + 1200.0 * (time - 6.0)
        } else if time < 9.0 {
            max
        } else {
            max - 600.0 * (time - 9.0)
        };
        offset.clamp(0.0, max)
    }

    /// Render the tall private-text page and return its RGB pixels (top down,
    /// 3 bytes per pixel) and each private value's page box
    /// `(kind, left, top, right, bottom)`. A box is the union of the value's
    /// own glyph extents from the pango layout, not the label's.
    fn render_private_text_page(
        path: &Path,
        lines: &[(&str, &str, &str)],
    ) -> (Vec<u8>, Vec<(String, f64, f64, f64, f64)>) {
        use gtk4::{cairo, pango};

        let mut surface = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            TEXT_PAGE_WIDTH as i32,
            TEXT_PAGE_HEIGHT as i32,
        )
        .expect("create the private-text page surface");
        let mut boxes = Vec::new();
        {
            let cr = cairo::Context::new(&surface).expect("create the private-text page context");
            cr.set_source_rgb(30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0);
            cr.paint().expect("paint the private-text page background");
            cr.set_source_rgb(0.90, 0.90, 0.90);
            let context = pangocairo::functions::create_context(&cr);
            for (index, (kind, label, value)) in lines.iter().enumerate() {
                let line = if kind.is_empty() {
                    (*label).to_string()
                } else {
                    format!("{label}: {value}")
                };
                let layout = pango::Layout::new(&context);
                let mut description = pango::FontDescription::new();
                description.set_family("Sans");
                description.set_absolute_size(TEXT_PAGE_FONT_SIZE * f64::from(pango::SCALE));
                layout.set_font_description(Some(&description));
                layout.set_text(&line);
                let y = TEXT_PAGE_FIRST_LINE + index as f64 * TEXT_PAGE_LINE_STEP;
                cr.move_to(TEXT_PAGE_MARGIN, y);
                pangocairo::functions::show_layout(&cr, &layout);
                if kind.is_empty() {
                    continue;
                }
                let start = (label.len() + 2) as i32;
                let end = start + value.len() as i32;
                let (mut left, mut top) = (f64::MAX, f64::MAX);
                let (mut right, mut bottom) = (f64::MIN, f64::MIN);
                for byte in start..end {
                    let pos = layout.index_to_pos(byte);
                    let scale = f64::from(pango::SCALE);
                    let x0 = TEXT_PAGE_MARGIN + f64::from(pos.x()) / scale;
                    let y0 = y + f64::from(pos.y()) / scale;
                    let x1 = x0 + f64::from(pos.width()) / scale;
                    let y1 = y0 + f64::from(pos.height()) / scale;
                    left = left.min(x0);
                    top = top.min(y0);
                    right = right.max(x1);
                    bottom = bottom.max(y1);
                }
                boxes.push(((*kind).to_string(), left, top, right, bottom));
            }
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let (width, height) = (surface.width() as u32, surface.height() as u32);
        let image = {
            let data = surface.data().expect("read the private-text page surface");
            crate::capture::editor::render::cairo_argb_to_rgba_image(width, height, stride, &data)
        };
        image.save(path).expect("write the private-text page PNG");
        let rgb = image::DynamicImage::ImageRgba8(image)
            .into_rgb8()
            .into_raw();
        (rgb, boxes)
    }

    /// Write one tall private-text page, a 12 s scroll over it and the
    /// per-frame truth into `APEXSHOT_REDACT_TEXT_CLIP_DIR`. The page is
    /// 1280x4000 of ordinary UI text with 3 emails, 2 phones, a card, an
    /// IBAN, an IPv4 address, 2 API keys, a JWT and a password on labelled
    /// lines. `scroll.mp4` is 1280x800, 60 fps, H.264 yuv420p at `-crf 12`;
    /// each frame is cropped from the page in Rust at its exact integer
    /// offset, so `truth.tsv` (`frame<TAB>kind<TAB>left<TAB>top<TAB>right<TAB>bottom`)
    /// knows every frame's box in frame pixels. Ignored because it writes
    /// files and runs ffmpeg.
    /// `APEXSHOT_REDACT_TEXT_CLIP_DIR=<dir> cargo test --release --lib generate_private_text_scroll_clip -- --ignored --nocapture`
    #[test]
    #[ignore = "writes the scrolling private-text clip and its truth"]
    fn generate_private_text_scroll_clip() {
        use std::io::Write;

        let Some(directory) = text_clip_dir() else {
            return;
        };
        std::fs::create_dir_all(&directory).expect("create the scrolling clip directory");

        let lines: &[(&str, &str, &str)] = &[
            ("", "Settings", ""),
            ("", "Account", ""),
            ("email", "Email", "jane.doe@example.com"),
            ("", "Privacy", ""),
            ("", "Notifications", ""),
            ("phone", "Phone", "+44 20 7946 0958"),
            ("", "Connected devices", ""),
            ("", "Automatic updates are on", ""),
            ("card", "Card", "4111 1111 1111 1111"),
            ("", "Version 4.1.2", ""),
            ("", "Last synced at 10:45", ""),
            ("email", "Backup email", "alex.smith+tag@example.co.uk"),
            ("", "Language: English", ""),
            ("", "Region: Europe", ""),
            ("iban", "IBAN", "GB82 WEST 1234 5698 7654 32"),
            ("", "Appearance", ""),
            ("", "Theme", ""),
            ("ipv4", "Server", "192.168.1.20"),
            ("", "Sound", ""),
            ("", "Display", ""),
            ("", "Network", ""),
            ("phone", "Support", "(415) 555-0132"),
            ("", "Storage", ""),
            ("", "About", ""),
            ("api-key", "API key", "ghp_0123456789abcdefghijABCDEFGHIJ"),
            ("", "Help", ""),
            ("", "Keyboard shortcuts", ""),
            ("", "Default browser", ""),
            ("", "Startup", ""),
            ("email", "Contact", "maria.garcia@example.org"),
            ("", "Battery saver", ""),
            ("", "Wi-Fi", ""),
            ("api-key", "API key", "sk_live_0123456789abcdefABCDEF"),
            ("", "Bluetooth", ""),
            ("", "Lock screen", ""),
            (
                "jwt",
                "Token",
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123XYZ",
            ),
            ("", "Date and time", ""),
            ("labelled-password", "Password", "hunter2!x"),
            ("", "Accessibility", ""),
            ("", "Check for updates", ""),
        ];
        let page_path = directory.join("page.png");
        let (page_rgb, boxes) = render_private_text_page(&page_path, lines);
        assert_eq!(
            page_rgb.len() as u32,
            TEXT_PAGE_WIDTH * TEXT_PAGE_HEIGHT * 3,
            "the page is one RGB image"
        );

        let clip_path = directory.join("scroll.mp4");
        let frame_count = (TEXT_CLIP_SECONDS * TEXT_CLIP_FPS).round() as usize;
        let mut child = crate::recording::editor::ffmpeg::ffmpeg_command()
            .args(["-y", "-nostdin", "-v", "error"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24"])
            .arg("-s")
            .arg(format!("{TEXT_CLIP_WIDTH}x{TEXT_CLIP_HEIGHT}"))
            .arg("-r")
            .arg(TEXT_CLIP_FPS.to_string())
            .arg("-i")
            .arg("pipe:0")
            .args([
                "-an", "-c:v", "libx264", "-preset", "medium", "-crf", "12", "-pix_fmt", "yuv420p",
            ])
            .arg(&clip_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start ffmpeg for the scrolling clip");
        let mut stdin = child.stdin.take().expect("ffmpeg stdin");
        let row_bytes = TEXT_CLIP_WIDTH as usize * 3;
        let mut frame = vec![0u8; TEXT_CLIP_HEIGHT as usize * row_bytes];
        let mut truth = String::new();
        for index in 0..frame_count {
            let time = index as f64 / TEXT_CLIP_FPS;
            let offset = text_scroll_offset(time).round() as usize;
            for row in 0..TEXT_CLIP_HEIGHT as usize {
                let page_at = (offset + row) * row_bytes;
                frame[row * row_bytes..(row + 1) * row_bytes]
                    .copy_from_slice(&page_rgb[page_at..page_at + row_bytes]);
            }
            stdin.write_all(&frame).expect("write a clip frame");
            for (kind, left, top, right, bottom) in &boxes {
                let visible_top = top.max(offset as f64);
                let visible_bottom = bottom.min(offset as f64 + f64::from(TEXT_CLIP_HEIGHT));
                if visible_bottom <= visible_top {
                    continue;
                }
                if (visible_bottom - visible_top) / (bottom - top) < 0.9 {
                    continue;
                }
                truth.push_str(&format!(
                    "{index}\t{kind}\t{}\t{}\t{}\t{}\n",
                    left.round() as i64,
                    (top - offset as f64).round() as i64,
                    right.round() as i64,
                    (bottom - offset as f64).round() as i64,
                ));
            }
        }
        drop(stdin);
        let output = child.wait_with_output().expect("finish the scrolling clip");
        assert!(
            output.status.success(),
            "ffmpeg failed writing {}: {}",
            clip_path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        let truth_path = directory.join("truth.tsv");
        std::fs::write(&truth_path, &truth).expect("write the scrolling clip truth");
        eprintln!(
            "[text-clip] wrote {} ({} frames at {:.0} fps) and {} truth rows to {}",
            clip_path.display(),
            frame_count,
            TEXT_CLIP_FPS,
            truth.lines().count(),
            directory.display()
        );
    }

    /// Check a Solid export of the scrolling clip: decode the source
    /// `scroll.mp4` and the export frame by frame at 1280x800, and require
    /// every truth box (shrunk by 2 px) to be changed in the export. A Solid
    /// mask repaints every pixel, so text pixels that still match the source
    /// are a leak; a value counts as uncovered when more than 10% of its
    /// pixels stay within 12 (mean absolute RGB difference) of the source.
    /// Ignored by default; it needs a real export.
    /// `APEXSHOT_REDACT_TEXT_CLIP_DIR=<dir> APEXSHOT_REDACT_EXPORT=<file> cargo test --release --lib check_private_text_in_export -- --ignored --nocapture`
    #[test]
    #[ignore = "checks a local exported file against the scrolling clip truth"]
    fn check_private_text_in_export() {
        let Some(directory) = text_clip_dir() else {
            return;
        };
        let Some(export) = std::env::var_os("APEXSHOT_REDACT_EXPORT").map(PathBuf::from) else {
            eprintln!("[text-export] set APEXSHOT_REDACT_EXPORT to the Solid export");
            return;
        };
        let source = directory.join("scroll.mp4");
        let truth_path = directory.join("truth.tsv");
        if !source.exists() || !truth_path.exists() {
            eprintln!(
                "[text-export] missing {} or {}; run generate_private_text_scroll_clip first",
                source.display(),
                truth_path.display()
            );
            return;
        }
        let export_metadata =
            crate::recording::editor::ffmpeg::probe_metadata(&export).expect("probe the export");
        if export_metadata.width != TEXT_CLIP_WIDTH || export_metadata.height != TEXT_CLIP_HEIGHT {
            eprintln!(
                "[text-export] export is {}x{}, expected {}x{}; stop",
                export_metadata.width, export_metadata.height, TEXT_CLIP_WIDTH, TEXT_CLIP_HEIGHT
            );
            return;
        }

        let mut truth: HashMap<usize, Vec<(String, (i32, i32, i32, i32))>> = HashMap::new();
        for row in std::fs::read_to_string(&truth_path)
            .expect("read the scrolling clip truth")
            .lines()
        {
            if row.trim().is_empty() {
                continue;
            }
            let mut parts = row.split('\t');
            let frame: usize = parts
                .next()
                .expect("a frame column")
                .parse()
                .expect("a frame index");
            let kind = parts.next().expect("a kind column").to_string();
            let left: i32 = parts
                .next()
                .expect("a left column")
                .parse()
                .expect("a left");
            let top: i32 = parts.next().expect("a top column").parse().expect("a top");
            let right: i32 = parts
                .next()
                .expect("a right column")
                .parse()
                .expect("a right");
            let bottom: i32 = parts
                .next()
                .expect("a bottom column")
                .parse()
                .expect("a bottom");
            truth
                .entry(frame)
                .or_default()
                .push((kind, (left, top, right, bottom)));
        }

        let cancel = AtomicBool::new(false);
        let filter = format!("scale={TEXT_CLIP_WIDTH}:{TEXT_CLIP_HEIGHT}:flags=bilinear");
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
                .expect("start ffmpeg for the text export check")
        };
        let mut source_child = decode(&source);
        let mut export_child = decode(&export);
        let mut source_out = source_child.stdout.take().expect("source stdout");
        let mut export_out = export_child.stdout.take().expect("export stdout");
        let frame_bytes = (TEXT_CLIP_WIDTH * TEXT_CLIP_HEIGHT * 3) as usize;
        let (mut src, mut exp) = (vec![0u8; frame_bytes], vec![0u8; frame_bytes]);
        let (mut frames, mut checked, mut uncovered) = (0usize, 0usize, 0usize);
        loop {
            let a = read_frame(&mut source_out, &mut src, &cancel).expect("read source frame");
            let b = read_frame(&mut export_out, &mut exp, &cancel).expect("read export frame");
            if matches!(a, FrameRead::EndBeforeFrame) || matches!(b, FrameRead::EndBeforeFrame) {
                break;
            }
            let frame = frames;
            frames += 1;
            let Some(rows) = truth.get(&frame) else {
                continue;
            };
            for (kind, (left, top, right, bottom)) in rows {
                let x0 = (*left + 2).max(0) as usize;
                let y0 = (*top + 2).max(0) as usize;
                let x1 = ((*right - 2).max(0) as usize).min(TEXT_CLIP_WIDTH as usize);
                let y1 = ((*bottom - 2).max(0) as usize).min(TEXT_CLIP_HEIGHT as usize);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                checked += 1;
                let mut unchanged = 0usize;
                let mut total = 0usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let at = (y * TEXT_CLIP_WIDTH as usize + x) * 3;
                        let difference = (u32::from(src[at].abs_diff(exp[at]))
                            + u32::from(src[at + 1].abs_diff(exp[at + 1]))
                            + u32::from(src[at + 2].abs_diff(exp[at + 2])))
                            / 3;
                        if difference <= 12 {
                            unchanged += 1;
                        }
                        total += 1;
                    }
                }
                if unchanged * 10 > total {
                    uncovered += 1;
                    let changed = 100.0 * (total - unchanged) as f64 / total.max(1) as f64;
                    eprintln!(
                        "[text-export] uncovered frame {frame} kind {kind} changed={changed:.0}%"
                    );
                }
            }
        }
        let _ = source_child.kill();
        let _ = export_child.kill();
        eprintln!(
            "[text-export] {frames} frames at {TEXT_CLIP_FPS:.0} fps: {checked} values checked, \
             {uncovered} uncovered"
        );
        assert_eq!(
            uncovered, 0,
            "{uncovered} private values are unchanged in the export"
        );
    }

    /// Measure private-text coverage on every frame of the scrolling clip.
    ///
    /// Scans `scroll.mp4` the way the app does (motion analysis first, then the
    /// text pass with that motion), then scores each `truth.tsv` row against
    /// the masks active at the frame's time: the fraction of the value's glyph
    /// box covered by one mask's rect, taken over the mask that covers the
    /// most. A row is uncovered below 98% coverage. Prints the row and
    /// uncovered counts, the uncovered rows by kind and by whole second, the
    /// mean mask-to-value area ratio over the covered rows, the scan time, and
    /// the first 20 uncovered rows with both boxes in pixels.
    ///
    /// It also scores frame-to-frame jitter. Truth rows are linked into value
    /// identities across consecutive frames by kind, size and nearest centre;
    /// for each linked pair whose rows are both export-covered and clear of the
    /// frame edge it prints the mean, p95 and maximum change of the four
    /// mask-to-value margins, split into moving and still pairs, the ten worst
    /// pairs, and the per-kind margin ranges. A separate `[text-margin]` block
    /// reports how far the rigid centre sits from each truth centre, plus the
    /// mean area ratio a range of `MARGIN_PX` values would produce. This only
    /// measures; it never asserts.
    ///
    /// The clip directory comes from `APEXSHOT_REDACT_TEXT_CLIP_DIR`; unset,
    /// the test prints a hint and returns.
    /// `APEXSHOT_REDACT_TEXT_CLIP_DIR=<dir> cargo test --release --lib measure_text_scroll_coverage -- --ignored --nocapture`
    #[test]
    #[ignore = "measures per-frame private-text coverage on the scrolling clip"]
    fn measure_text_scroll_coverage() {
        use std::collections::BTreeMap;

        let Some(directory) = text_clip_dir() else {
            return;
        };
        let clip = directory.join("scroll.mp4");
        let truth_path = directory.join("truth.tsv");
        if !clip.exists() || !truth_path.exists() {
            eprintln!(
                "[text-coverage] missing {} or {}; run generate_private_text_scroll_clip first",
                clip.display(),
                truth_path.display()
            );
            return;
        }

        let metadata = crate::recording::editor::ffmpeg::probe_metadata(&clip)
            .expect("probe the scrolling clip");
        let duration = metadata.duration_seconds;
        let width = f64::from(TEXT_CLIP_WIDTH);
        let height = f64::from(TEXT_CLIP_HEIGHT);

        // frame, kind, and the value's glyph box in frame pixels.
        let mut truth: Vec<(usize, String, (f64, f64, f64, f64))> = Vec::new();
        for row in std::fs::read_to_string(&truth_path)
            .expect("read the scrolling clip truth")
            .lines()
        {
            if row.trim().is_empty() {
                continue;
            }
            let mut parts = row.split('\t');
            let frame: usize = parts
                .next()
                .expect("a frame column")
                .parse()
                .expect("a frame index");
            let kind = parts.next().expect("a kind column").to_string();
            let mut coordinate = || -> f64 {
                parts
                    .next()
                    .expect("a box column")
                    .parse()
                    .expect("a box coordinate")
            };
            let left = coordinate();
            let top = coordinate();
            let right = coordinate();
            let bottom = coordinate();
            truth.push((frame, kind, (left, top, right, bottom)));
        }

        let cancel = AtomicBool::new(false);
        let motion = super::super::motion::analyze(&clip, duration).expect("analyze the scroll");
        let started = Instant::now();
        let masks = scan_text(
            &clip,
            duration,
            &cancel,
            None,
            Some(&motion),
            false,
            |_, _, _| {},
        )
        .expect("scan the scrolling clip");
        let elapsed = started.elapsed().as_secs_f64();
        eprintln!(
            "[text-coverage] scan: {elapsed:.2}s for {duration:.1}s of video, {} masks, {} spans",
            masks.len(),
            masks.iter().map(|mask| mask.spans.len()).sum::<usize>()
        );

        // Every span must sit on the native frame grid: the export switches a
        // span on half a frame early, which is only safe on frame boundaries.
        let frame_step = 1.0 / TEXT_CLIP_FPS;
        let mut span_total = 0usize;
        let mut misaligned = 0usize;
        for mask in &masks {
            for span in &mask.spans {
                span_total += 1;
                let start_frames = span.start / frame_step;
                let end_frames = span.end / frame_step;
                if (start_frames - start_frames.round()).abs() > 1e-6
                    || (end_frames - end_frames.round()).abs() > 1e-6
                {
                    misaligned += 1;
                }
            }
        }
        eprintln!("[text-coverage] misaligned spans: {misaligned} of {span_total}");

        // The export switches each mask's drawbox on half a frame before a
        // span's start and off half a frame after its end, and each mask
        // follows its own spans. A span that carries another frame's rect
        // leaks even when `rect_at` credits the frame, so emulate the export
        // exactly: the latest activation at or before the frame time, among
        // the spans still deactivated after it.
        let half_frame = 0.5 / TEXT_CLIP_FPS;
        let export_rect_at = |mask: &RedactionMask, time: f64| -> Option<RedactionRect> {
            let mut chosen: Option<(f64, RedactionRect)> = None;
            for span in &mask.spans {
                let activation = span.start - half_frame;
                if activation > time || span.end + half_frame <= time {
                    continue;
                }
                if chosen.map_or(true, |(latest, _)| activation > latest) {
                    chosen = Some((activation, span.rect));
                }
            }
            chosen.map(|(_, rect)| rect)
        };
        // The chosen span itself, index and time range, for the union
        // diagnostics.
        let export_span_at =
            |mask: &RedactionMask, time: f64| -> Option<(usize, f64, f64, RedactionRect)> {
                let mut chosen: Option<(f64, usize, f64, f64, RedactionRect)> = None;
                for (index, span) in mask.spans.iter().enumerate() {
                    let activation = span.start - half_frame;
                    if activation > time || span.end + half_frame <= time {
                        continue;
                    }
                    if chosen.map_or(true, |(latest, _, _, _, _)| activation > latest) {
                        chosen = Some((activation, index, span.start, span.end, span.rect));
                    }
                }
                chosen.map(|(_, index, start, end, rect)| (index, start, end, rect))
            };

        // Fraction of `value` covered by one normalized rect, in frame pixels.
        let coverage = |rect: RedactionRect, value: (f64, f64, f64, f64)| {
            let (left, top) = (rect.left * width, rect.top * height);
            let (right, bottom) = (rect.right * width, rect.bottom * height);
            let overlap_width = right.min(value.2) - left.max(value.0);
            let overlap_height = bottom.min(value.3) - top.max(value.1);
            if overlap_width <= 0.0 || overlap_height <= 0.0 {
                0.0
            } else {
                let area = (value.2 - value.0).max(1e-9) * (value.3 - value.1).max(1e-9);
                (overlap_width * overlap_height) / area
            }
        };

        // A truth box can sit a pixel or two outside the frame, while masks are
        // rightly clamped to it, so compare only the part of the value that is
        // on screen. A row with less than half its box inside the frame cannot
        // be judged this way and is skipped.
        let clip_to_frame = |value: (f64, f64, f64, f64)| -> Option<(f64, f64, f64, f64)> {
            let (left, top) = (value.0.max(0.0), value.1.max(0.0));
            let (right, bottom) = (value.2.min(width), value.3.min(height));
            let inside = (right - left).max(0.0) * (bottom - top).max(0.0);
            let total = (value.2 - value.0).max(1e-9) * (value.3 - value.1).max(1e-9);
            (inside > 0.0 && inside >= 0.5 * total).then_some((left, top, right, bottom))
        };

        // What the viewer actually sees: the bounding box of every mask the
        // export draws over the value at this frame, not only the single mask
        // that covers most of it.
        let union_rect_at = |time: f64, value: (f64, f64, f64, f64)| -> Option<RedactionRect> {
            let mut union: Option<RedactionRect> = None;
            for mask in &masks {
                let Some(rect) = export_rect_at(mask, time) else {
                    continue;
                };
                let left = (rect.left * width).max(value.0);
                let top = (rect.top * height).max(value.1);
                let right = (rect.right * width).min(value.2);
                let bottom = (rect.bottom * height).min(value.3);
                if right <= left || bottom <= top {
                    continue;
                }
                union = Some(match union {
                    Some(current) => RedactionRect {
                        left: current.left.min(rect.left),
                        top: current.top.min(rect.top),
                        right: current.right.max(rect.right),
                        bottom: current.bottom.max(rect.bottom),
                    },
                    None => rect,
                });
            }
            union
        };

        let track_dump = FINALIZED_TRACKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        eprintln!(
            "[text-track] {} tracks recorded for {} masks",
            track_dump.len(),
            masks.len()
        );

        // One row per truth box with the mask the export actually draws over
        // it, kept for the frame-to-frame jitter metric below.
        struct JitterRow {
            frame: usize,
            kind: String,
            value: (f64, f64, f64, f64),
            mask: Option<RedactionRect>,
            covered: bool,
        }
        let mut jitter_rows: Vec<JitterRow> = Vec::new();

        let mut uncovered = 0usize;
        let mut export_uncovered = 0usize;
        let mut union_uncovered = 0usize;
        let mut skipped = 0usize;
        let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_second = vec![0usize; duration.ceil().max(1.0) as usize];
        let mut ratio_sum = 0.0_f64;
        let mut covered = 0usize;
        let mut details: Vec<String> = Vec::new();
        let mut export_details: Vec<String> = Vec::new();
        for (frame, kind, value) in &truth {
            let Some(value) = clip_to_frame(*value) else {
                skipped += 1;
                continue;
            };
            let time = *frame as f64 / TEXT_CLIP_FPS;
            let mut best_coverage = 0.0_f64;
            let mut best_mask: Option<RedactionRect> = None;
            for mask in &masks {
                let Some(rect) = mask.rect_at(time) else {
                    continue;
                };
                let fraction = coverage(rect, value);
                if fraction > best_coverage {
                    best_coverage = fraction;
                    best_mask = Some(rect);
                }
            }
            // The point the export actually draws for this frame.
            let mut export_coverage = 0.0_f64;
            let mut export_mask: Option<RedactionRect> = None;
            for mask in &masks {
                let Some(rect) = export_rect_at(mask, time) else {
                    continue;
                };
                let fraction = coverage(rect, value);
                if fraction > export_coverage {
                    export_coverage = fraction;
                    export_mask = Some(rect);
                }
            }
            if union_rect_at(time, value).map_or(0.0, |rect| coverage(rect, value)) < 0.98 {
                union_uncovered += 1;
            }
            jitter_rows.push(JitterRow {
                frame: *frame,
                kind: kind.clone(),
                value,
                mask: export_mask,
                covered: export_coverage >= 0.98,
            });
            if export_coverage < 0.98 {
                export_uncovered += 1;
                if export_details.len() < 20 {
                    export_details.push(match export_mask {
                        Some(rect) => format!(
                            "frame {frame} {kind}: {:.1}% covered, value \
                             [{:.0},{:.0},{:.0},{:.0}] mask [{:.0},{:.0},{:.0},{:.0}]",
                            export_coverage * 100.0,
                            value.0,
                            value.1,
                            value.2,
                            value.3,
                            rect.left * width,
                            rect.top * height,
                            rect.right * width,
                            rect.bottom * height,
                        ),
                        None => format!(
                            "frame {frame} {kind}: no active mask, value \
                             [{:.0},{:.0},{:.0},{:.0}]",
                            value.0, value.1, value.2, value.3,
                        ),
                    });
                }
            }
            if best_coverage >= 0.98 {
                covered += 1;
                if let Some(rect) = best_mask {
                    let mask_area = ((rect.right - rect.left) * width).max(0.0)
                        * ((rect.bottom - rect.top) * height).max(0.0);
                    let value_area = (value.2 - value.0).max(1e-9) * (value.3 - value.1).max(1e-9);
                    ratio_sum += mask_area / value_area;
                }
                continue;
            }
            uncovered += 1;
            *by_kind.entry(kind.clone()).or_default() += 1;
            let second = (*frame as f64 / TEXT_CLIP_FPS).floor() as usize;
            if let Some(slot) = by_second.get_mut(second) {
                *slot += 1;
            }
            if details.len() < 20 {
                details.push(match best_mask {
                    Some(rect) => format!(
                        "frame {frame} {kind}: {:.1}% covered, value [{:.0},{:.0},{:.0},{:.0}] \
                         mask [{:.0},{:.0},{:.0},{:.0}]",
                        best_coverage * 100.0,
                        value.0,
                        value.1,
                        value.2,
                        value.3,
                        rect.left * width,
                        rect.top * height,
                        rect.right * width,
                        rect.bottom * height,
                    ),
                    None => format!(
                        "frame {frame} {kind}: no active mask, value \
                         [{:.0},{:.0},{:.0},{:.0}]",
                        value.0, value.1, value.2, value.3,
                    ),
                });
            }
        }

        eprintln!(
            "[text-coverage] {} rows ({skipped} skipped outside the frame), {uncovered} uncovered",
            truth.len()
        );
        eprintln!(
            "[text-coverage] export-emulated uncovered: {export_uncovered} of {} rows",
            truth.len()
        );
        eprintln!(
            "[text-coverage] export-union uncovered: {union_uncovered} of {} rows",
            truth.len()
        );
        let by_kind: Vec<String> = by_kind
            .iter()
            .map(|(kind, count)| format!("{kind}={count}"))
            .collect();
        eprintln!(
            "[text-coverage] uncovered by kind: [{}]",
            by_kind.join(", ")
        );
        let by_second: Vec<String> = by_second
            .iter()
            .enumerate()
            .map(|(second, count)| format!("{second}s={count}"))
            .collect();
        eprintln!(
            "[text-coverage] uncovered by second: [{}]",
            by_second.join(", ")
        );
        eprintln!(
            "[text-coverage] mean mask/value area over {covered} covered rows: {:.2}",
            ratio_sum / covered.max(1) as f64
        );
        eprintln!("[text-coverage] scan: {elapsed:.2}s");
        for detail in export_details {
            eprintln!("[text-coverage] export-uncovered {detail}");
        }
        for detail in details {
            eprintln!("[text-coverage] uncovered {detail}");
        }

        // Jitter: how much a mask's four margins to its value change from one
        // frame to the next. Rows are linked into value identities across
        // consecutive frames by kind, size and nearest centre. Only pairs
        // where both rows are export-covered and both boxes stay clear of the
        // frame edge are scored, so clamping and truncation cannot fake a
        // stable margin.
        let centre =
            |value: (f64, f64, f64, f64)| ((value.0 + value.2) / 2.0, (value.1 + value.3) / 2.0);
        let margins = |mask: RedactionRect, value: (f64, f64, f64, f64)| -> [f64; 4] {
            [
                mask.left * width - value.0,
                value.2 - mask.right * width,
                mask.top * height - value.1,
                value.3 - mask.bottom * height,
            ]
        };
        let touches_edge = |value: (f64, f64, f64, f64), mask: RedactionRect| -> bool {
            let mask_edge = mask.left * width <= 0.5
                || mask.top * height <= 0.5
                || mask.right * width >= width - 0.5
                || mask.bottom * height >= height - 0.5;
            let value_edge = value.0 <= 0.5
                || value.1 <= 0.5
                || value.2 >= width - 0.5
                || value.3 >= height - 0.5;
            mask_edge || value_edge
        };

        // Per-kind margin ranges and the rigid-centre error over every
        // eligible row. The centre error says how far a fixed-size box
        // centred on the placement would sit from the value; its maximum sets
        // the margin that keeps the value covered.
        let mut kind_ranges: BTreeMap<String, [[f64; 2]; 4]> = BTreeMap::new();
        let mut centre_errors: Vec<f64> = Vec::new();
        let mut centre_worst: Vec<(f64, usize, String)> = Vec::new();
        // Mask width, height and value area of each eligible row, in pixels,
        // so the area ratio a different MARGIN_PX would produce can be
        // projected from this one run.
        let mut margin_areas: Vec<(f64, f64, f64)> = Vec::new();
        for row in &jitter_rows {
            let Some(mask) = row.mask else {
                continue;
            };
            if !row.covered || touches_edge(row.value, mask) {
                continue;
            }
            let row_margins = margins(mask, row.value);
            let range = kind_ranges
                .entry(row.kind.clone())
                .or_insert([[f64::MAX, f64::MIN]; 4]);
            for index in 0..4 {
                range[index][0] = range[index][0].min(row_margins[index]);
                range[index][1] = range[index][1].max(row_margins[index]);
            }
            let (mask_x, mask_y) = (
                (mask.left + mask.right) / 2.0 * width,
                (mask.top + mask.bottom) / 2.0 * height,
            );
            let (value_x, value_y) = centre(row.value);
            let error = ((mask_x - value_x).powi(2) + (mask_y - value_y).powi(2)).sqrt();
            centre_errors.push(error);
            centre_worst.push((error, row.frame, row.kind.clone()));
            let value_area =
                (row.value.2 - row.value.0).max(1e-9) * (row.value.3 - row.value.1).max(1e-9);
            margin_areas.push((
                (mask.right - mask.left) * width,
                (mask.bottom - mask.top) * height,
                value_area,
            ));
        }
        centre_errors.sort_by(f64::total_cmp);
        let centre_max = centre_errors.last().copied().unwrap_or(0.0);
        let centre_p99 = if centre_errors.is_empty() {
            0.0
        } else {
            centre_errors[(((centre_errors.len() - 1) as f64) * 0.99).round() as usize]
        };
        eprintln!(
            "[text-margin] rigid centre vs truth centre over {} rows: p99 {:.2}px, max {:.2}px",
            centre_errors.len(),
            centre_p99,
            centre_max
        );
        centre_worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (error, frame, kind) in centre_worst.iter().take(10) {
            eprintln!("[text-margin] worst frame {frame} {kind}: {error:.2}px");
        }
        for margin in [3.0_f64, 4.0, 5.0, 6.0, 7.0, 8.0] {
            let extra = (margin - MARGIN_PX).max(0.0);
            let ratio = margin_areas
                .iter()
                .map(|(mask_width, mask_height, value_area)| {
                    (mask_width + 2.0 * extra) * (mask_height + 2.0 * extra) / value_area
                })
                .sum::<f64>()
                / margin_areas.len().max(1) as f64;
            eprintln!(
                "[text-margin] projected mean area ratio with MARGIN_PX={margin:.0}: {ratio:.2}"
            );
        }

        // Group rows by frame so each row can find its previous-frame identity.
        let mut by_frame: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, row) in jitter_rows.iter().enumerate() {
            by_frame.entry(row.frame).or_default().push(index);
        }
        let mut jitters: Vec<f64> = Vec::new();
        let mut moving_jitters: Vec<f64> = Vec::new();
        let mut still_jitters: Vec<f64> = Vec::new();
        let mut union_jitters: Vec<f64> = Vec::new();
        let mut union_moving: Vec<f64> = Vec::new();
        let mut union_still: Vec<f64> = Vec::new();
        let mut union_worst: Vec<(
            f64,
            usize,
            String,
            [f64; 4],
            [f64; 4],
            (f64, f64, f64, f64),
            (f64, f64, f64, f64),
        )> = Vec::new();
        let mut worst: Vec<(
            f64,
            usize,
            String,
            [f64; 4],
            [f64; 4],
            bool,
            (f64, f64, f64, f64),
            (f64, f64, f64, f64),
        )> = Vec::new();
        let mut linked = 0usize;
        let mut excluded = 0usize;
        for (&frame, indices) in &by_frame {
            let Some(previous_indices) = by_frame.get(&(frame.saturating_sub(1))) else {
                continue;
            };
            if frame == 0 {
                continue;
            }
            for &index in indices {
                let row = &jitter_rows[index];
                let (value_x, value_y) = centre(row.value);
                let row_width = row.value.2 - row.value.0;
                let row_height = row.value.3 - row.value.1;
                let mut best: Option<(f64, usize)> = None;
                for &previous_index in previous_indices {
                    let previous = &jitter_rows[previous_index];
                    if previous.kind != row.kind {
                        continue;
                    }
                    let previous_width = previous.value.2 - previous.value.0;
                    let previous_height = previous.value.3 - previous.value.1;
                    if (previous_width - row_width).abs() > 2.0
                        || (previous_height - row_height).abs() > 2.0
                    {
                        continue;
                    }
                    let (previous_x, previous_y) = centre(previous.value);
                    let distance =
                        ((previous_x - value_x).powi(2) + (previous_y - value_y).powi(2)).sqrt();
                    if distance < 120.0 && best.map_or(true, |(nearest, _)| distance < nearest) {
                        best = Some((distance, previous_index));
                    }
                }
                let Some((_, previous_index)) = best else {
                    continue;
                };
                let previous = &jitter_rows[previous_index];
                let (Some(row_mask), Some(previous_mask)) = (row.mask, previous.mask) else {
                    excluded += 1;
                    continue;
                };
                if !row.covered
                    || !previous.covered
                    || touches_edge(row.value, row_mask)
                    || touches_edge(previous.value, previous_mask)
                {
                    excluded += 1;
                    continue;
                }
                let before = margins(previous_mask, previous.value);
                let after = margins(row_mask, row.value);
                let jitter = before
                    .iter()
                    .zip(after.iter())
                    .map(|(before, after)| (before - after).abs())
                    .fold(0.0_f64, f64::max);
                let (previous_x, previous_y) = centre(previous.value);
                let moved =
                    ((previous_x - value_x).powi(2) + (previous_y - value_y).powi(2)).sqrt() > 0.5;
                linked += 1;
                jitters.push(jitter);
                if moved {
                    moving_jitters.push(jitter);
                } else {
                    still_jitters.push(jitter);
                }
                // The same pair scored on the union of every mask drawn over
                // the value, which is what the viewer's black area is.
                let union_before =
                    union_rect_at(previous.frame as f64 / TEXT_CLIP_FPS, previous.value);
                let union_after = union_rect_at(frame as f64 / TEXT_CLIP_FPS, row.value);
                if let (Some(union_before), Some(union_after)) = (union_before, union_after) {
                    if !touches_edge(previous.value, union_before)
                        && !touches_edge(row.value, union_after)
                    {
                        let union_before_margins = margins(union_before, previous.value);
                        let union_after_margins = margins(union_after, row.value);
                        let union_jitter = union_before_margins
                            .iter()
                            .zip(union_after_margins.iter())
                            .map(|(before, after)| (before - after).abs())
                            .fold(0.0_f64, f64::max);
                        if union_jitter > 3.0 {
                            eprintln!(
                                "[text-jitter] union pair frame {}->{frame} {}: {union_jitter:.1}px \
                                 before {union_before_margins:.1?} after {union_after_margins:.1?} \
                                 value {:.0?}",
                                previous.frame, row.kind, row.value
                            );
                            union_worst.push((
                                union_jitter,
                                frame,
                                row.kind.clone(),
                                union_before_margins,
                                union_after_margins,
                                previous.value,
                                row.value,
                            ));
                        }
                        union_jitters.push(union_jitter);
                        if moved {
                            union_moving.push(union_jitter);
                        } else {
                            union_still.push(union_jitter);
                        }
                    }
                }
                worst.push((
                    jitter,
                    frame,
                    row.kind.clone(),
                    before,
                    after,
                    moved,
                    row.value,
                    previous.value,
                ));
            }
        }
        let summarise = |values: &mut Vec<f64>| -> (usize, f64, f64, f64) {
            values.sort_by(f64::total_cmp);
            if values.is_empty() {
                return (0, 0.0, 0.0, 0.0);
            }
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let p95 = values[(((values.len() - 1) as f64) * 0.95).round() as usize];
            (values.len(), mean, p95, *values.last().unwrap_or(&0.0))
        };
        let (all_count, all_mean, all_p95, all_max) = summarise(&mut jitters);
        eprintln!(
            "[text-jitter] {all_count} pairs ({linked} linked, {excluded} excluded): mean \
             {all_mean:.2}px, p95 {all_p95:.2}px, max {all_max:.2}px"
        );
        let (moving_count, moving_mean, moving_p95, moving_max) = summarise(&mut moving_jitters);
        eprintln!(
            "[text-jitter] moving {moving_count} pairs: mean {moving_mean:.2}px, p95 \
             {moving_p95:.2}px, max {moving_max:.2}px"
        );
        let (still_count, still_mean, still_p95, still_max) = summarise(&mut still_jitters);
        eprintln!(
            "[text-jitter] still {still_count} pairs: mean {still_mean:.2}px, p95 \
             {still_p95:.2}px, max {still_max:.2}px"
        );
        let (union_count, union_mean, union_p95, union_max) = summarise(&mut union_jitters);
        eprintln!(
            "[text-jitter] union {union_count} pairs: mean {union_mean:.2}px, p95 \
             {union_p95:.2}px, max {union_max:.2}px"
        );
        let (union_moving_count, union_moving_mean, union_moving_p95, union_moving_max) =
            summarise(&mut union_moving);
        eprintln!(
            "[text-jitter] union moving {union_moving_count} pairs: mean {union_moving_mean:.2}px, \
             p95 {union_moving_p95:.2}px, max {union_moving_max:.2}px"
        );
        let (union_still_count, union_still_mean, union_still_p95, union_still_max) =
            summarise(&mut union_still);
        eprintln!(
            "[text-jitter] union still {union_still_count} pairs: mean {union_still_mean:.2}px, \
             p95 {union_still_p95:.2}px, max {union_still_max:.2}px"
        );
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (jitter, frame, kind, before, after, moved, _, _) in worst.iter().take(10) {
            eprintln!(
                "[text-jitter] worst frame {frame} {kind} ({}): jitter {jitter:.1}px before \
                 [{:.1},{:.1},{:.1},{:.1}] after [{:.1},{:.1},{:.1},{:.1}]",
                if *moved { "moving" } else { "still" },
                before[0],
                before[1],
                before[2],
                before[3],
                after[0],
                after[1],
                after[2],
                after[3],
            );
        }
        for (kind, ranges) in &kind_ranges {
            eprintln!(
                "[text-jitter] {kind} margins: left {:.1}..{:.1}px, right {:.1}..{:.1}px, \
                 top {:.1}..{:.1}px, bottom {:.1}..{:.1}px",
                ranges[0][0],
                ranges[0][1],
                ranges[1][0],
                ranges[1][1],
                ranges[2][0],
                ranges[2][1],
                ranges[3][0],
                ranges[3][1],
            );
        }

        // Explain every pair still above the gate: which masks cover the
        // value on each frame and what tracks produced them.
        let intersects = |rect: RedactionRect, value: (f64, f64, f64, f64)| -> bool {
            let left = (rect.left * width).max(value.0);
            let top = (rect.top * height).max(value.1);
            let right = (rect.right * width).min(value.2);
            let bottom = (rect.bottom * height).min(value.3);
            right > left && bottom > top
        };
        for (jitter, frame, kind, _, _, _, value, previous_value) in &worst {
            if *jitter <= 3.0 {
                continue;
            }
            eprintln!(
                "[text-track] pair frame {}->{} {kind}: best-jitter {jitter:.1}px",
                frame.saturating_sub(1),
                frame
            );
            for (at, truth) in [(frame.saturating_sub(1), *previous_value), (*frame, *value)] {
                let time = at as f64 / TEXT_CLIP_FPS;
                for (index, mask) in masks.iter().enumerate() {
                    let Some(rect) = export_rect_at(mask, time) else {
                        continue;
                    };
                    if !intersects(rect, truth) {
                        continue;
                    }
                    let first = mask.spans.first().map_or(0.0, |span| span.start);
                    let last = mask.spans.last().map_or(0.0, |span| span.end);
                    eprintln!(
                        "[text-track]   frame {at} mask {index}: {} spans {first:.2}..{last:.2}s \
                         active [{:.0},{:.0},{:.0},{:.0}] size {:.0}x{:.0}",
                        mask.spans.len(),
                        rect.left * width,
                        rect.top * height,
                        rect.right * width,
                        rect.bottom * height,
                        (rect.right - rect.left) * width,
                        (rect.bottom - rect.top) * height,
                    );
                    if let Some(track) = track_dump.get(index) {
                        eprintln!("[text-track]     track has {} detections", track.len());
                        for (detection_time, detection_rect) in
                            track.iter().filter(|(t, _)| (t - time).abs() <= 0.6)
                        {
                            let (offset_x, offset_y) = motion.offset(*detection_time);
                            eprintln!(
                                "[text-track]     det t={detection_time:.2} size {:.0}x{:.0} \
                                 page-centre ({:.0},{:.0})",
                                (detection_rect.right - detection_rect.left) * width,
                                (detection_rect.bottom - detection_rect.top) * height,
                                (detection_rect.left + detection_rect.right) / 2.0 * width
                                    - offset_x * width,
                                (detection_rect.top + detection_rect.bottom) / 2.0 * height
                                    - offset_y * height,
                            );
                        }
                    }
                }
            }
        }

        // The same explanation for every union pair over the gate: the chosen
        // span, its index in the mask, the spans around it, and the nearest
        // detection, so a stale non-riding span is identifiable.
        for (jitter, frame, kind, before_margins, after_margins, previous_value, value) in
            &union_worst
        {
            eprintln!(
                "[text-track] union pair frame {}->{} {kind}: union-jitter {jitter:.1}px \
                 before {before_margins:.1?} after {after_margins:.1?}",
                frame.saturating_sub(1),
                frame
            );
            for (at, truth) in [(frame.saturating_sub(1), *previous_value), (*frame, *value)] {
                let time = at as f64 / TEXT_CLIP_FPS;
                eprintln!(
                    "[text-track]   frame {at} value [{:.1},{:.1},{:.1},{:.1}]",
                    truth.0, truth.1, truth.2, truth.3
                );
                for (index, mask) in masks.iter().enumerate() {
                    let Some((span_index, span_start, span_end, rect)) = export_span_at(mask, time)
                    else {
                        continue;
                    };
                    if !intersects(rect, truth) {
                        continue;
                    }
                    let first = mask.spans.first().map_or(0.0, |span| span.start);
                    let last = mask.spans.last().map_or(0.0, |span| span.end);
                    eprintln!(
                        "[text-track]     mask {index}: {} spans {first:.3}..{last:.3}s, chosen \
                         span {span_index} [{span_start:.3},{span_end:.3}) rect \
                         [{:.0},{:.0},{:.0},{:.0}] size {:.0}x{:.0}",
                        mask.spans.len(),
                        rect.left * width,
                        rect.top * height,
                        rect.right * width,
                        rect.bottom * height,
                        (rect.right - rect.left) * width,
                        (rect.bottom - rect.top) * height,
                    );
                    for (other_index, span) in mask.spans.iter().enumerate() {
                        if (span.start - time).abs() > 0.05 && (span.end - time).abs() > 0.05 {
                            continue;
                        }
                        eprintln!(
                            "[text-track]       span {other_index} [{:.3},{:.3}) rect \
                             [{:.0},{:.0},{:.0},{:.0}]",
                            span.start,
                            span.end,
                            span.rect.left * width,
                            span.rect.top * height,
                            span.rect.right * width,
                            span.rect.bottom * height,
                        );
                    }
                    if let Some(track) = track_dump.get(index) {
                        let mut nearest: Option<(f64, f64, RedactionRect)> = None;
                        for (detection_time, detection_rect) in track {
                            let distance = (detection_time - span_start).abs();
                            if nearest.map_or(true, |(best, _, _)| distance < best) {
                                nearest = Some((distance, *detection_time, *detection_rect));
                            }
                        }
                        if let Some((distance, detection_time, detection_rect)) = nearest {
                            eprintln!(
                                "[text-track]       track {} dets, nearest to span start \
                                 t={detection_time:.3} delta {distance:.3}s size {:.0}x{:.0}; \
                                 last det t={:.3}",
                                track.len(),
                                (detection_rect.right - detection_rect.left) * width,
                                (detection_rect.bottom - detection_rect.top) * height,
                                track.last().map_or(0.0, |(t, _)| *t),
                            );
                        }
                    }
                }
            }
        }
    }
}
