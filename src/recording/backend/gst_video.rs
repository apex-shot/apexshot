//! In-process GStreamer NVENC video for 50/60fps window captures.
//!
//! Frames go to `nvh264enc`, the compressed stream is muxed into streamable
//! Matroska, and those bytes are written to ffmpeg's stdin, which keeps its
//! own muxer, audio inputs, and flags with `-c:v copy`. The raw ffmpeg pipe
//! stays the fallback: the caller selects this path only for an MP4 window
//! capture at 50fps or above on NVENC without a Resolution cap.

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames a disposable startup probe pushes before its pipeline ends.
const PROBE_FRAMES: u32 = 2;
/// Time the probe gets to produce encoded video.
const PROBE_GRACE: Duration = Duration::from_secs(3);
/// Time the recording pipeline gets to report a startup error.
const STARTUP_GRACE: Duration = Duration::from_millis(100);
/// Encoded buffers the appsink holds while the ffmpeg writer catches up.
const MAX_ENCODED_BUFFERS: u32 = 64;
/// Full frames the appsrc queue may hold before the capture loop stops.
const MAX_QUEUED_FRAMES: u64 = 2;
/// Time the closing frame gets to find room in a full appsrc queue.
const CLOSING_FRAME_GRACE: Duration = Duration::from_secs(2);
/// H.264 NVENC's largest supported picture, after the even-size crop.
const MAX_NVENC_DIMENSION: u32 = 4096;
/// Bound on probe output held while looking for the first encoded cluster.
const MAX_PROBE_BYTES: usize = 8 * 1024 * 1024;
/// Matroska Cluster element id; its presence proves encoded video, not only
/// the container header a muxer emits before the first frame.
const EBML_CLUSTER_ID: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];

/// One high-frame-rate window stream, at the captured frame size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::recording) struct NvencVideoRequest {
    pub(in crate::recording) width: u32,
    pub(in crate::recording) height: u32,
    pub(in crate::recording) fps: u32,
    pub(in crate::recording) qp: u32,
}

impl NvencVideoRequest {
    fn frame_bytes(self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * 4
    }

    fn output_width(self) -> u32 {
        self.width & !1
    }

    fn output_height(self) -> u32 {
        self.height & !1
    }
}

/// Whether a recording should encode its video in-process instead of piping
/// raw frames to ffmpeg. A Resolution cap keeps the existing ffmpeg path,
/// which still applies it.
pub(in crate::recording) fn nvenc_inprocess_eligible(
    request: NvencVideoRequest,
    window_target: bool,
    mp4: bool,
    nvenc_available: bool,
    max_resolution: Option<(u32, u32)>,
    encoder_props: &str,
) -> bool {
    window_target
        && request.fps >= 50
        && mp4
        && nvenc_available
        && max_resolution.is_none()
        && encoder_props.trim().is_empty()
        && request.width >= 2
        && request.height >= 2
        && request.output_width() >= 2
        && request.output_height() >= 2
        && request.output_width() <= MAX_NVENC_DIMENSION
        && request.output_height() <= MAX_NVENC_DIMENSION
}

/// Crops needed to turn an odd capture size into an even encoder size.
fn crop_properties(request: NvencVideoRequest) -> Option<&'static str> {
    match (request.width % 2, request.height % 2) {
        (0, 0) => None,
        (1, 0) => Some("right=1"),
        (0, 1) => Some("bottom=1"),
        _ => Some("right=1 bottom=1"),
    }
}

fn required_elements(request: NvencVideoRequest) -> Vec<&'static str> {
    let mut elements = vec!["nvh264enc", "videorate", "h264parse", "matroskamux"];
    if crop_properties(request).is_some() {
        elements.push("videocrop");
    }
    elements
}

/// NVENC property sets to try in order: the measured preset first, then a
/// version-independent set for plugins that name presets differently.
fn nvenc_property_sets(request: NvencVideoRequest) -> [String; 2] {
    let qp = request.qp;
    let gop = request.fps.saturating_mul(2).max(1);
    [
        format!(
            "preset=p5 tune=high-quality rc-mode=constqp qp-const-i={qp} qp-const-p={qp} \
             qp-const-b={qp} bframes=0 rc-lookahead=0 gop-size={gop} spatial-aq=true \
             temporal-aq=true"
        ),
        format!(
            "rc-mode=constqp qp-const-i={qp} qp-const-p={qp} qp-const-b={qp} bframes=0 \
             rc-lookahead=0 gop-size={gop} spatial-aq=true temporal-aq=true"
        ),
    ]
}

fn pipeline_description(request: NvencVideoRequest, nvenc_properties: &str) -> String {
    let crop = crop_properties(request)
        .map(|properties| format!("! videocrop {properties} "))
        .unwrap_or_default();
    format!(
        concat!(
            "appsrc name=source format=time block=false max-bytes={max_bytes} ",
            "caps=\"video/x-raw,format=RGBA,width={width},height={height},framerate={fps}/1\" ",
            "{crop}",
            "! videorate ! video/x-raw,width={output_width},height={output_height},framerate={fps}/1 ",
            "! nvh264enc {properties} ",
            "! video/x-h264,profile=high ! h264parse ! matroskamux streamable=true ",
            "! appsink name=encoded sync=false max-buffers={max_buffers} enable-last-sample=false",
        ),
        max_bytes = request.frame_bytes() * MAX_QUEUED_FRAMES,
        width = request.width,
        height = request.height,
        fps = request.fps,
        crop = crop,
        output_width = request.output_width(),
        output_height = request.output_height(),
        properties = nvenc_properties,
        max_buffers = MAX_ENCODED_BUFFERS,
    )
}

/// A frame kept alive by the GStreamer buffer without copying its pixels.
struct RgbaFrame(Arc<Vec<u8>>);

impl AsRef<[u8]> for RgbaFrame {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::recording) enum FrameOutcome {
    Accepted,
    Skipped,
}

/// A running NVENC pipeline plus the thread draining its compressed output
/// into ffmpeg.
pub(in crate::recording) struct GstNvencVideo {
    pipeline: gst::Pipeline,
    appsrc: gst_app::AppSrc,
    appsink: gst_app::AppSink,
    fps: u32,
    halt: Arc<AtomicBool>,
    done: Option<mpsc::Receiver<()>>,
    writer: Option<std::thread::JoinHandle<()>>,
    write_error: Arc<Mutex<Option<std::io::Error>>>,
    accepted_frames: u64,
    skipped_frames: u64,
}

impl GstNvencVideo {
    /// Verify the encoder with a disposable pipeline, then start the
    /// recording pipeline. A failure returns the error so the caller can
    /// start the raw path instead.
    pub(in crate::recording) fn start(request: NvencVideoRequest) -> Result<Self, String> {
        super::super::gst_audio::ensure_gst_initialized()?;
        for element in required_elements(request) {
            if gst::ElementFactory::find(element).is_none() {
                return Err(format!("GStreamer element '{element}' is not installed"));
            }
        }
        let properties = probe(request)?;
        let (pipeline, appsrc, appsink) = build_pipeline(request, &properties)?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|err| format!("GStreamer NVENC pipeline did not start: {err:?}"))?;

        let mut video = Self {
            pipeline,
            appsrc,
            appsink,
            fps: request.fps.max(1),
            halt: Arc::new(AtomicBool::new(false)),
            done: None,
            writer: None,
            write_error: Arc::new(Mutex::new(None)),
            accepted_frames: 0,
            skipped_frames: 0,
        };
        let deadline = Instant::now() + STARTUP_GRACE;
        while Instant::now() < deadline {
            if let Some(err) = video.poll_bus_error() {
                video.abort();
                return Err(format!("GStreamer NVENC pipeline did not start: {err}"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(video)
    }

    /// Queue one frame at its media time. appsrc's `block=false` only signals
    /// `enough-data`; it does not enforce `max-bytes`, so the caller bounds
    /// the queue itself and reports every skipped frame.
    pub(in crate::recording) fn submit_frame(
        &mut self,
        frame: &Arc<Vec<u8>>,
        pts_us: u64,
    ) -> Result<FrameOutcome, String> {
        let frame_bytes = frame.len() as u64;
        if !queue_has_room(self.appsrc.current_level_bytes(), frame_bytes) {
            self.skipped_frames += 1;
            return Ok(FrameOutcome::Skipped);
        }
        let mut buffer = gst::Buffer::from_slice(RgbaFrame(Arc::clone(frame)));
        {
            let buffer = buffer
                .get_mut()
                .ok_or("GStreamer NVENC buffer is not writable")?;
            buffer.set_pts(gst::ClockTime::from_nseconds(pts_us.saturating_mul(1_000)));
            buffer.set_duration(gst::ClockTime::from_nseconds(
                1_000_000_000 / u64::from(self.fps),
            ));
        }
        match self.appsrc.push_buffer(buffer) {
            Ok(_) => {
                self.accepted_frames += 1;
                Ok(FrameOutcome::Accepted)
            }
            Err(err) => {
                let detail = self
                    .poll_bus_error()
                    .map(|err| format!(": {err}"))
                    .unwrap_or_default();
                Err(format!(
                    "GStreamer NVENC rejected a frame ({err:?}){detail}"
                ))
            }
        }
    }

    pub(in crate::recording) fn frame_counts(&self) -> (u64, u64) {
        (self.accepted_frames, self.skipped_frames)
    }

    /// Error ffmpeg's stdin writer stopped on, if any.
    pub(in crate::recording) fn take_write_error(&self) -> Option<std::io::Error> {
        self.write_error
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }

    /// Hand the drained compressed stream to ffmpeg. The fd must already be
    /// non-blocking, so a stalled ffmpeg cannot wedge the writer thread.
    pub(in crate::recording) fn attach_writer(&mut self, stdin: std::process::ChildStdin) {
        let appsink = self.appsink.clone();
        let halt = Arc::clone(&self.halt);
        let write_error = Arc::clone(&self.write_error);
        let (done_tx, done_rx) = mpsc::channel();
        self.done = Some(done_rx);
        self.writer = Some(std::thread::spawn(move || {
            let mut output = stdin;
            while !halt.load(Ordering::Acquire) {
                match appsink.try_pull_sample(gst::ClockTime::from_mseconds(100)) {
                    Some(sample) => {
                        let Some(bytes) = sample_bytes(&sample) else {
                            if let Ok(mut slot) = write_error.lock() {
                                *slot = Some(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "encoded video sample was unreadable",
                                ));
                            }
                            break;
                        };
                        match write_interruptible(&mut output, &bytes, &halt) {
                            Ok(true) => {}
                            Ok(false) => break,
                            Err(err) => {
                                if let Ok(mut slot) = write_error.lock() {
                                    *slot = Some(err);
                                }
                                break;
                            }
                        }
                    }
                    None => {
                        if appsink.is_eos() {
                            break;
                        }
                    }
                }
            }
            let _ = done_tx.send(());
        }));
    }

    /// First pipeline error without consuming a healthy stream.
    pub(in crate::recording) fn poll_bus_error(&self) -> Option<String> {
        bus_error(&self.pipeline)
    }

    /// Normal save: queue the closing frame, end the stream, and drain the
    /// encoder into ffmpeg. Errors here mean the file may be short.
    pub(in crate::recording) fn finish(
        mut self,
        tail: Option<(Arc<Vec<u8>>, u64)>,
    ) -> Result<(), String> {
        let mut result = Ok(());
        if let Some((frame, pts_us)) = tail {
            result = self.push_closing_frame(&frame, pts_us);
        }
        // EOS must still be sent after a failed closing frame, or the writer
        // can only be stopped by its timeout.
        if let Err(err) = self.appsrc.end_of_stream() {
            if result.is_ok() {
                result = Err(format!("could not end the GStreamer NVENC stream: {err:?}"));
            }
        }
        let drained = self.join_writer(Duration::from_secs(20));
        let _ = self.pipeline.set_state(gst::State::Null);
        if result.is_ok() {
            result = drained;
        }
        result
    }

    /// Discard or restart: stop the writer without EOS and release NVENC.
    /// The file is removed, so a writer or pipeline error here is expected.
    pub(in crate::recording) fn abort(&mut self) {
        self.halt.store(true, Ordering::Release);
        let _ = self.join_writer(Duration::from_secs(2));
        let _ = self.pipeline.set_state(gst::State::Null);
    }

    fn push_closing_frame(&mut self, frame: &Arc<Vec<u8>>, pts_us: u64) -> Result<(), String> {
        let deadline = Instant::now() + CLOSING_FRAME_GRACE;
        loop {
            match self.submit_frame(frame, pts_us)? {
                FrameOutcome::Accepted => return Ok(()),
                FrameOutcome::Skipped if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                FrameOutcome::Skipped => return Err(
                    "the closing video frame could not be queued: the encoder queue stayed full"
                        .into(),
                ),
            }
        }
    }

    fn join_writer(&mut self, timeout: Duration) -> Result<(), String> {
        let Some(done) = self.done.take() else {
            return Ok(());
        };
        let drained = wait_for_writer(&done, timeout, &self.halt, || self.poll_bus_error());
        match self.writer.take() {
            Some(writer) if writer.is_finished() => {
                let _ = writer.join();
            }
            // A writer blocked in a pipe write exits on its own once ffmpeg
            // stops reading; joining it here would hang the teardown.
            Some(writer) => drop(writer),
            None => {}
        }
        if let Some(err) = self.take_write_error() {
            return Err(format!(
                "ffmpeg stopped reading the encoded video stream: {err}"
            ));
        }
        if drained.is_ok() {
            if let Some(err) = self.poll_bus_error() {
                return Err(format!(
                    "GStreamer NVENC pipeline failed while draining: {err}"
                ));
            }
        }
        drained
    }
}

impl Drop for GstNvencVideo {
    fn drop(&mut self) {
        self.halt.store(true, Ordering::Release);
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn queue_has_room(current_level_bytes: u64, frame_bytes: u64) -> bool {
    current_level_bytes.saturating_add(frame_bytes) <= frame_bytes * MAX_QUEUED_FRAMES
}

fn build_pipeline(
    request: NvencVideoRequest,
    nvenc_properties: &str,
) -> Result<(gst::Pipeline, gst_app::AppSrc, gst_app::AppSink), String> {
    let description = pipeline_description(request, nvenc_properties);
    let element = gst::parse::launch_full(&description, None, gst::ParseFlags::FATAL_ERRORS)
        .map_err(|err| format!("GStreamer NVENC pipeline is unavailable: {err}"))?;
    let pipeline = element
        .downcast::<gst::Pipeline>()
        .map_err(|_| "GStreamer NVENC element was not a pipeline".to_string())?;
    let appsrc = pipeline
        .by_name("source")
        .and_then(|element| element.downcast::<gst_app::AppSrc>().ok())
        .ok_or("GStreamer NVENC pipeline has no appsrc")?;
    let appsink = pipeline
        .by_name("encoded")
        .and_then(|element| element.downcast::<gst_app::AppSink>().ok())
        .ok_or("GStreamer NVENC pipeline has no appsink")?;
    Ok((pipeline, appsrc, appsink))
}

/// Try each property set with a disposable pipeline and return the one that
/// encoded actual video, so a failed preset or device falls back to ffmpeg.
fn probe(request: NvencVideoRequest) -> Result<String, String> {
    let mut last_error = String::from("GStreamer NVENC pipeline could not be built");
    for properties in nvenc_property_sets(request) {
        match probe_with(request, &properties) {
            Ok(()) => return Ok(properties),
            Err(err) => last_error = err,
        }
    }
    Err(last_error)
}

fn probe_with(request: NvencVideoRequest, nvenc_properties: &str) -> Result<(), String> {
    let (pipeline, appsrc, appsink) = build_pipeline(request, nvenc_properties)?;
    let result = (|| {
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|err| format!("GStreamer NVENC probe did not start: {err:?}"))?;
        push_probe_frames(request, &appsrc, &appsink, &pipeline)
    })();
    let _ = pipeline.set_state(gst::State::Null);
    result
}

fn push_probe_frames(
    request: NvencVideoRequest,
    appsrc: &gst_app::AppSrc,
    appsink: &gst_app::AppSink,
    pipeline: &gst::Pipeline,
) -> Result<(), String> {
    let frame = Arc::new(vec![0u8; request.frame_bytes() as usize]);
    let frame_ns = 1_000_000_000 / u64::from(request.fps.max(1));
    for index in 0..u64::from(PROBE_FRAMES) {
        let mut buffer = gst::Buffer::from_slice(RgbaFrame(Arc::clone(&frame)));
        {
            let buffer = buffer
                .get_mut()
                .ok_or("GStreamer NVENC probe buffer is not writable")?;
            buffer.set_pts(gst::ClockTime::from_nseconds(index * frame_ns));
            buffer.set_duration(gst::ClockTime::from_nseconds(frame_ns));
        }
        appsrc
            .push_buffer(buffer)
            .map_err(|err| format!("GStreamer NVENC probe refused a frame ({err:?})"))?;
    }
    let _ = appsrc.end_of_stream();

    let deadline = Instant::now() + PROBE_GRACE;
    let mut seen = Vec::new();
    loop {
        if let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
            if let Some(bytes) = sample_bytes(&sample) {
                let from = seen.len().saturating_sub(EBML_CLUSTER_ID.len() - 1);
                seen.extend_from_slice(&bytes);
                if contains_cluster(&seen[from..]) {
                    return Ok(());
                }
                if seen.len() > MAX_PROBE_BYTES {
                    return Err("GStreamer NVENC probe produced only container data".into());
                }
            }
        }
        if let Some(err) = bus_error(pipeline) {
            return Err(format!("GStreamer NVENC probe failed: {err}"));
        }
        if Instant::now() >= deadline {
            return Err("GStreamer NVENC probe produced no encoded video".into());
        }
    }
}

fn contains_cluster(bytes: &[u8]) -> bool {
    bytes
        .windows(EBML_CLUSTER_ID.len())
        .any(|window| window == EBML_CLUSTER_ID)
}

fn bus_error(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    bus.iter_timed(gst::ClockTime::ZERO).find_map(|message| {
        if let gst::MessageView::Error(err) = message.view() {
            Some(err.error().to_string())
        } else {
            None
        }
    })
}

fn wait_for_writer(
    done: &mpsc::Receiver<()>,
    timeout: Duration,
    halt: &AtomicBool,
    mut pipeline_error: impl FnMut() -> Option<String>,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        match done.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("encoded video writer stopped without finishing".into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(err) = pipeline_error() {
                    halt.store(true, Ordering::Release);
                    let _ = done.recv_timeout(Duration::from_secs(1));
                    return Err(format!(
                        "GStreamer NVENC pipeline failed while draining: {err}"
                    ));
                }
                if Instant::now() >= deadline {
                    halt.store(true, Ordering::Release);
                    let _ = done.recv_timeout(Duration::from_secs(1));
                    return Err("encoded video writer did not finish in time".into());
                }
            }
        }
    }
}

/// Write all of `bytes` or return `Ok(false)` once `halt` is set. The fd is
/// non-blocking, so a stopped ffmpeg cannot block cancellation.
fn write_interruptible(
    output: &mut std::process::ChildStdin,
    bytes: &[u8],
    halt: &AtomicBool,
) -> std::io::Result<bool> {
    let mut offset = 0;
    while offset < bytes.len() {
        match output.write(&bytes[offset..]) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => offset += written,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if halt.load(Ordering::Acquire) {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

fn sample_bytes(sample: &gst::Sample) -> Option<Vec<u8>> {
    let buffer = sample.buffer()?;
    let map = buffer.map_readable().ok()?;
    Some(map.as_slice().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(width: u32, height: u32, fps: u32) -> NvencVideoRequest {
        NvencVideoRequest {
            width,
            height,
            fps,
            qp: 18,
        }
    }

    fn native_request() -> NvencVideoRequest {
        request(2744, 1458, 60)
    }

    #[test]
    fn in_process_video_is_limited_to_high_frame_rate_window_captures() {
        let native = native_request();
        assert!(nvenc_inprocess_eligible(native, true, true, true, None, ""));
        assert!(nvenc_inprocess_eligible(
            request(1920, 1200, 50),
            true,
            true,
            true,
            None,
            ""
        ));
        assert!(!nvenc_inprocess_eligible(
            request(2744, 1458, 30),
            true,
            true,
            true,
            None,
            ""
        ));
        assert!(!nvenc_inprocess_eligible(
            native, false, true, true, None, ""
        ));
        assert!(!nvenc_inprocess_eligible(
            native, true, true, false, None, ""
        ));
        assert!(!nvenc_inprocess_eligible(
            native, true, false, true, None, ""
        ));
        assert!(!nvenc_inprocess_eligible(
            native,
            true,
            true,
            true,
            Some((1920, 1080)),
            ""
        ));
        assert!(!nvenc_inprocess_eligible(
            native,
            true,
            true,
            true,
            None,
            "profile=baseline"
        ));
    }

    #[test]
    fn in_process_video_accepts_odd_capture_sizes_by_cropping_one_edge() {
        let odd = request(2745, 1458, 60);
        assert!(nvenc_inprocess_eligible(odd, true, true, true, None, ""));
        assert_eq!((odd.output_width(), odd.output_height()), (2744, 1458));
        assert!(nvenc_inprocess_eligible(
            request(2745, 1459, 60),
            true,
            true,
            true,
            None,
            ""
        ));

        let description = pipeline_description(odd, &nvenc_property_sets(odd)[0]);
        assert!(description
            .contains("caps=\"video/x-raw,format=RGBA,width=2745,height=1458,framerate=60/1\""));
        assert!(description.contains("! videocrop right=1 "));
        assert!(description.contains("video/x-raw,width=2744,height=1458,framerate=60/1"));

        let tall = pipeline_description(
            request(2744, 1459, 60),
            &nvenc_property_sets(request(2744, 1459, 60))[0],
        );
        assert!(tall.contains("! videocrop bottom=1 "));
        assert!(!tall.contains("videocrop right=1"));

        let both = pipeline_description(
            request(2745, 1459, 60),
            &nvenc_property_sets(request(2745, 1459, 60))[0],
        );
        assert!(both.contains("! videocrop right=1 bottom=1 "));
    }

    #[test]
    fn in_process_video_rejects_sizes_outside_nvenc_bounds() {
        for (width, height) in [(1, 1458), (2744, 0), (4098, 1458), (2744, 8193)] {
            assert!(
                !nvenc_inprocess_eligible(request(width, height, 60), true, true, true, None, ""),
                "{width}x{height}"
            );
        }
        assert!(nvenc_inprocess_eligible(
            request(4097, 1458, 60),
            true,
            true,
            true,
            None,
            ""
        ));
    }

    #[test]
    fn in_process_pipeline_is_bounded_and_encodes_the_capture_size() {
        let description =
            pipeline_description(native_request(), &nvenc_property_sets(native_request())[0]);
        assert!(description.contains("format=RGBA,width=2744,height=1458,framerate=60/1"));
        assert!(description.contains("max-bytes=32006016"));
        assert!(description.contains("videorate"));
        assert!(description.contains("nvh264enc preset=p5"));
        assert!(description.contains("rc-mode=constqp"));
        assert!(description.contains("qp-const-i=18"));
        assert!(description.contains("bframes=0 rc-lookahead=0"));
        assert!(description.contains("gop-size=120"));
        assert!(description.contains("matroskamux streamable=true"));
        assert!(description.contains("appsink name=encoded sync=false max-buffers=64"));
    }

    #[test]
    fn in_process_pipeline_falls_back_to_a_lean_property_set() {
        let [measured, lean] = nvenc_property_sets(native_request());
        assert!(measured.contains("preset=p5 tune=high-quality"));
        assert!(!lean.contains("preset="));
        for properties in [&measured, &lean] {
            assert!(properties.contains("rc-mode=constqp"));
            assert!(properties.contains("bframes=0"));
            assert!(properties.contains("rc-lookahead=0"));
        }
    }

    #[test]
    fn the_frame_queue_stops_at_two_full_frames() {
        let frame = 2744 * 1458 * 4;
        assert!(queue_has_room(0, frame));
        assert!(queue_has_room(frame, frame));
        assert!(!queue_has_room(2 * frame, frame));
        assert!(!queue_has_room(2 * frame + 1, frame));
    }

    #[test]
    fn writer_completion_timeout_and_pipeline_failure_are_reported() {
        let halt = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        tx.send(()).unwrap();
        assert!(wait_for_writer(&rx, Duration::from_millis(100), &halt, || None).is_ok());

        let (_tx, rx) = mpsc::channel::<()>();
        let err = wait_for_writer(&rx, Duration::from_millis(100), &halt, || None)
            .expect_err("a silent writer must time out");
        assert!(err.contains("did not finish"));
        assert!(halt.load(Ordering::Acquire));

        let halt = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        let err = wait_for_writer(&rx, Duration::from_secs(5), &halt, || {
            Some("encoder died".into())
        })
        .expect_err("a pipeline error must end the wait");
        assert!(err.contains("encoder died"));
        drop(tx);
    }

    #[test]
    fn a_writer_that_stops_without_finishing_is_an_error() {
        let halt = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel::<()>();
        drop(tx);
        let err = wait_for_writer(&rx, Duration::from_secs(5), &halt, || None)
            .expect_err("a disconnected writer must not count as success");
        assert!(err.contains("without finishing"));
    }

    #[cfg(unix)]
    #[test]
    fn a_full_pipe_stops_writing_when_cancelled() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("sh")
            .args(["-c", "sleep 5"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        super::super::ffmpeg_process::set_child_stdin_nonblocking(&input).unwrap();
        let halt = Arc::new(AtomicBool::new(false));
        let canceller = Arc::clone(&halt);
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            canceller.store(true, Ordering::Release);
        });
        let bytes = vec![7u8; 8 * 1024 * 1024];
        let started = Instant::now();
        let result = write_interruptible(&mut input, &bytes, &halt);
        assert!(matches!(result, Ok(false)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = child.kill();
        let _ = child.wait();
        canceller.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn production_encoder_writes_an_odd_width_stream_into_a_copied_mp4() {
        use std::process::{Command, Stdio};

        super::super::super::gst_audio::ensure_gst_initialized()
            .expect("GStreamer must initialize before checking encoder availability");
        if gst::ElementFactory::find("nvh264enc").is_none()
            || !super::super::super::wf_recorder::should_use_nvenc()
        {
            crate::test_support::skip_without_media("GStreamer NVENC is unavailable");
            return;
        }
        if Command::new("ffmpeg").arg("-version").output().is_err()
            || Command::new("ffprobe").arg("-version").output().is_err()
        {
            crate::test_support::skip_without_media("ffmpeg or ffprobe is missing");
            return;
        }

        struct TempOutput(std::path::PathBuf);
        impl Drop for TempOutput {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let request = request(321, 180, 60);
        let mut video = GstNvencVideo::start(request)
            .expect("GStreamer NVENC must start on a machine with ffmpeg NVENC");
        let output = TempOutput(
            std::env::temp_dir().join(format!("apexshot-gst-video-{}.mp4", std::process::id())),
        );
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "warning",
                "-nostats",
                "-f",
                "matroska",
                "-i",
                "pipe:0",
                "-c:v",
                "copy",
                "-bsf:v",
                "h264_metadata=video_full_range_flag=0:colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1",
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
                "-flush_packets",
                "1",
            ])
            .arg(&output.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("ffmpeg");
        let stdin = child.stdin.take().expect("ffmpeg stdin");
        super::super::ffmpeg_process::set_child_stdin_nonblocking(&stdin).unwrap();
        video.attach_writer(stdin);
        let mut stderr = child.stderr.take().expect("ffmpeg stderr");
        let stderr_reader = std::thread::spawn(move || {
            use std::io::Read;
            let mut output = String::new();
            let _ = stderr.read_to_string(&mut output);
            output
        });

        let frame_bytes = (request.width * request.height * 4) as usize;
        let started = Instant::now();
        let mut last = None;
        for index in 0..=60u64 {
            let mut pixels = vec![0u8; frame_bytes];
            let value = (index * 4) as u8;
            for pixel in pixels.chunks_exact_mut(4) {
                pixel[0] = value;
                pixel[1] = value.wrapping_add(64);
                pixel[2] = 128;
                pixel[3] = 255;
            }
            let frame = Arc::new(pixels);
            let pts_us = index * 1_000_000 / u64::from(request.fps);
            if video.submit_frame(&frame, pts_us).expect("submit frame") == FrameOutcome::Accepted {
                last = Some((frame, pts_us));
            }
            let due = started + Duration::from_nanos(pts_us * 1_000);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }

        let (accepted, skipped) = video.frame_counts();
        assert!(accepted >= 50, "accepted={accepted} skipped={skipped}");
        let tail = last.map(|(frame, pts_us)| (frame, pts_us + 1_000_000 / u64::from(request.fps)));
        video.finish(tail).expect("finish the encoded stream");

        let status = child.wait().expect("wait for ffmpeg");
        let stderr = stderr_reader.join().unwrap_or_default();
        assert!(status.success(), "ffmpeg exited {status}: {stderr}");

        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v",
                "-count_frames",
                "-show_entries",
                "stream=width,height,nb_read_frames:format=duration",
                "-of",
                "json",
            ])
            .arg(&output.0)
            .output()
            .expect("ffprobe");
        let json: serde_json::Value =
            serde_json::from_slice(&probe.stdout).expect("ffprobe reports JSON");
        assert_eq!(json["streams"][0]["width"], serde_json::json!(320));
        assert_eq!(json["streams"][0]["height"], serde_json::json!(180));
        let frames: u64 = json["streams"][0]["nb_read_frames"]
            .as_str()
            .expect("frame count")
            .parse()
            .expect("frame count number");
        assert!(frames >= 50, "frames={frames}");
        let duration: f64 = json["format"]["duration"]
            .as_str()
            .expect("duration")
            .parse()
            .expect("duration number");
        assert!((duration - 1.03).abs() < 0.3, "duration={duration}");
    }

    #[cfg(unix)]
    #[test]
    fn a_dead_ffmpeg_surfaces_as_a_write_error() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("sh")
            .args(["-c", "exit 0"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let _ = child.wait();
        super::super::ffmpeg_process::set_child_stdin_nonblocking(&input).unwrap();
        let halt = AtomicBool::new(false);
        let err = write_interruptible(&mut input, &[0u8; 4096], &halt)
            .expect_err("a closed pipe must fail the write");
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    }
}
