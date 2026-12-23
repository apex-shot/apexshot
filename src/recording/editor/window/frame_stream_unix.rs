//! A video stream that hands every decoded frame to GTK with its own
//! presentation timestamp.
//!
//! `gtk4::MediaFile` reports the timestamp of the frame on screen only a few
//! times a second, so anything that follows the picture from that timestamp
//! trails it between reports. This stream owns the GStreamer pipeline, pulls
//! the decoded frames itself, and updates the stream's timestamp for every
//! frame at the moment the picture is invalidated. The redaction masks are
//! drawn by a widget of their own, so they need exactly that: one timestamp
//! per frame, in the same main-loop iteration that changes the picture.
//!
//! The pipeline is video only. The editor plays the composition's sound from
//! its own pipeline, and this stream is always muted, so decoding audio here
//! would only duplicate work. The stream is a `gtk4::MediaStream` subclass so
//! callers can hold the base class and fall back to `gtk4::MediaFile` when
//! GStreamer or one of the elements is unavailable (Windows and minimal
//! installs).

use glib::translate::*;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{MediaFile, MediaStream};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// The pixel format handed to GTK. `videoconvert` produces RGBA, which maps
/// one-to-one onto GDK's straight-alpha 8-bit format.
const GDK_FORMAT: gdk::MemoryFormat = gdk::MemoryFormat::R8g8b8a8;

/// One decoded frame on its way from the streaming thread to the main thread.
struct FrameData {
    bytes: Vec<u8>,
    stride: usize,
    width: i32,
    height: i32,
    pts_us: i64,
    /// The seek generation current when the frame was pulled. A frame from an
    /// older generation is stale and is dropped on the main thread.
    generation: u64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FrameStream {
        pub(super) pipeline: RefCell<Option<gst::Pipeline>>,
        pub(super) appsink: RefCell<Option<gst_app::AppSink>>,
        pub(super) bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        pub(super) width: Cell<i32>,
        pub(super) height: Cell<i32>,
        /// Bumped for every seek and every source swap. Frames pulled under an
        /// older value never reach the picture.
        pub(super) generation: Arc<AtomicU64>,
        /// The generation of the seek that has not completed yet, if any.
        pub(super) awaiting: Cell<Option<u64>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FrameStream {
        const NAME: &'static str = "ApexShotFrameStream";
        type Type = super::FrameStream;
        type ParentType = MediaStream;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for FrameStream {
        fn dispose(&self) {
            self.bus_watch.take();
            if let Some(pipeline) = self.pipeline.borrow_mut().take() {
                let _ = pipeline.set_state(gst::State::Null);
            }
            self.appsink.take();
        }
    }

    impl MediaStreamImpl for FrameStream {
        fn play(&self) -> bool {
            let Some(pipeline) = self.pipeline.borrow().as_ref().cloned() else {
                return false;
            };
            pipeline.set_state(gst::State::Playing).is_ok()
        }

        fn pause(&self) {
            if let Some(pipeline) = self.pipeline.borrow().as_ref().cloned() {
                let _ = pipeline.set_state(gst::State::Paused);
            }
        }

        fn seek(&self, timestamp: i64) {
            if !self.request_seek(timestamp) {
                self.obj().seek_failed();
            }
        }

        fn realize(&self, _surface: gdk::Surface) {}
        fn unrealize(&self, _surface: gdk::Surface) {}
        fn update_audio(&self, _muted: bool, _volume: f64) {}
    }

    impl PaintableImpl for FrameStream {
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let texture = self.texture.borrow();
            if let Some(texture) = texture.as_ref() {
                snapshot.append_texture(
                    texture,
                    &gtk4::graphene::Rect::new(0.0, 0.0, width as f32, height as f32),
                );
            }
        }

        fn current_image(&self) -> gdk::Paintable {
            self.texture
                .borrow()
                .clone()
                .map(|texture| texture.upcast())
                .unwrap_or_else(empty_paintable)
        }

        fn flags(&self) -> gdk::PaintableFlags {
            // The source can be swapped for another video of another size, so
            // the size is not static; the contents change every frame anyway.
            gdk::PaintableFlags::empty()
        }

        fn intrinsic_width(&self) -> i32 {
            self.width.get()
        }

        fn intrinsic_height(&self) -> i32 {
            self.height.get()
        }

        fn intrinsic_aspect_ratio(&self) -> f64 {
            let width = self.width.get();
            let height = self.height.get();
            if width > 0 && height > 0 {
                width as f64 / height as f64
            } else {
                0.0
            }
        }
    }

    impl FrameStream {
        /// Replace the source. The old pipeline is taken to `NULL` and its
        /// watch removed before the new one is built.
        pub(super) fn set_path(&self, path: Option<&Path>) {
            let stream = self.obj();
            if stream.is_seeking() {
                stream.seek_failed();
            }
            if stream.is_playing() {
                stream.pause();
            }
            if stream.is_prepared() {
                stream.stream_unprepared();
            }

            self.bus_watch.take();
            if let Some(pipeline) = self.pipeline.borrow_mut().take() {
                let _ = pipeline.set_state(gst::State::Null);
            }
            self.appsink.take();
            self.awaiting.set(None);
            self.generation.fetch_add(1, Ordering::SeqCst);

            self.texture.replace(None);
            self.width.set(0);
            self.height.set(0);
            stream.invalidate_size();
            stream.invalidate_contents();

            let Some(path) = path else {
                return;
            };
            if let Some((pipeline, sink)) = build_pipeline(path, self.generation.clone(), &stream) {
                self.pipeline.replace(Some(pipeline.clone()));
                self.appsink.replace(Some(sink));
                let bus = pipeline.bus().expect("a pipeline always has a bus");
                if let Ok(guard) = Self::watch_bus(&bus, &stream) {
                    self.bus_watch.replace(Some(guard));
                }
                if pipeline.set_state(gst::State::Paused).is_err() {
                    let _ = pipeline.set_state(gst::State::Null);
                    self.pipeline.replace(None);
                    self.appsink.replace(None);
                    self.bus_watch.take();
                }
            }
        }

        fn watch_bus(
            bus: &gst::Bus,
            stream: &super::FrameStream,
        ) -> Result<gst::bus::BusWatchGuard, glib::BoolError> {
            let weak = stream.downgrade();
            bus.add_watch_local(move |_, message| {
                let Some(stream) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                match message.view() {
                    gst::MessageView::Eos(_) => stream.imp().handle_eos(),
                    gst::MessageView::Error(error) => {
                        // The app-facing MediaStream wrapper does not bind
                        // `gerror`, the implementation-side error setter.
                        unsafe {
                            gtk4::ffi::gtk_media_stream_gerror(
                                stream.upcast_ref::<MediaStream>().to_glib_none().0,
                                error.error().into_glib_ptr(),
                            );
                        }
                        return glib::ControlFlow::Break;
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
        }

        fn handle_eos(&self) {
            let stream = self.obj();
            if stream.is_loop() {
                // A looping stream seeks back and keeps playing; the stream
                // never reports ended, so the crop dialog's preview loops.
                if self.request_seek(0) {
                    return;
                }
            }
            if stream.is_prepared() && !stream.is_ended() {
                stream.stream_ended();
            }
        }

        /// Seek to `timestamp_us` and remember the generation whose first
        /// frame completes it. False when there is no pipeline or the seek
        /// event was refused.
        fn request_seek(&self, timestamp_us: i64) -> bool {
            let Some(pipeline) = self.pipeline.borrow().as_ref().cloned() else {
                return false;
            };
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            self.awaiting.set(Some(generation));
            let target = gst::ClockTime::from_useconds(timestamp_us.max(0) as u64);
            let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
            if pipeline.seek_simple(flags, target).is_err() {
                self.awaiting.set(None);
                return false;
            }
            true
        }

        /// Show one frame and report the seek it completes. Runs on the main
        /// thread, so the texture, the timestamp notification, and the
        /// invalidation land in one step: the masks update in the same GTK
        /// frame as the picture.
        pub(super) fn present(&self, frame: FrameData) {
            if frame.generation != self.generation.load(Ordering::SeqCst) {
                return;
            }
            let stream = self.obj();
            if !stream.is_prepared() {
                let duration = self
                    .pipeline
                    .borrow()
                    .as_ref()
                    .and_then(|pipeline| pipeline.query_duration::<gst::ClockTime>())
                    .map(|duration| duration.useconds() as i64)
                    .unwrap_or(0);
                stream.stream_prepared(false, true, true, duration);
            }
            let bytes = glib::Bytes::from_owned(frame.bytes);
            let texture = gdk::MemoryTexture::new(
                frame.width,
                frame.height,
                GDK_FORMAT,
                &bytes,
                frame.stride,
            );
            let resized = self.width.get() != frame.width || self.height.get() != frame.height;
            self.width.set(frame.width);
            self.height.set(frame.height);
            self.texture.replace(Some(texture.upcast()));
            stream.update(frame.pts_us);
            if resized {
                stream.invalidate_size();
            }
            stream.invalidate_contents();
            if self.awaiting.get() == Some(frame.generation) {
                self.awaiting.set(None);
                if stream.is_seeking() {
                    stream.seek_success();
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct FrameStream(ObjectSubclass<imp::FrameStream>)
        @extends MediaStream,
        @implements gdk::Paintable;
}

impl FrameStream {
    pub(super) fn new() -> Self {
        glib::Object::builder().build()
    }

    /// A stream for `path`; it prerolls immediately, so the first frame is
    /// ready when the caller's main loop runs.
    pub(super) fn for_path(path: &Path) -> Self {
        let stream = Self::new();
        stream.set_path(Some(path));
        stream
    }

    pub(super) fn set_path(&self, path: Option<&Path>) {
        self.imp().set_path(path);
    }
}

/// Whether the frame stream can run here: GStreamer initialized and every
/// element the pipeline is built from exists.
fn frame_stream_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        if crate::recording::gst_audio::ensure_gst_initialized().is_err() {
            return false;
        }
        ["filesrc", "decodebin", "videoconvert", "appsink"]
            .iter()
            .all(|name| gst::ElementFactory::find(name).is_some())
    })
}

/// Build `filesrc ! decodebin ! videoconvert ! appsink`, with the sink
/// callbacks handing every frame to `stream` on the main context.
fn build_pipeline(
    path: &Path,
    generation: Arc<AtomicU64>,
    stream: &FrameStream,
) -> Option<(gst::Pipeline, gst_app::AppSink)> {
    if !frame_stream_available() {
        return None;
    }
    let make =
        |name: &str| -> Option<gst::Element> { gst::ElementFactory::make(name).build().ok() };
    let src = make("filesrc")?;
    src.set_property("location", path.to_string_lossy().as_ref());
    let decode = make("decodebin")?;
    let convert = make("videoconvert")?;
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .build();
    let sink = gst_app::AppSink::builder()
        .name("apexshot_frame_sink")
        .caps(&caps)
        .sync(true)
        .max_buffers(2)
        .drop(false)
        .build();
    let sink_element: gst::Element = sink.clone().upcast();

    let pipeline = gst::Pipeline::new();
    pipeline
        .add_many([&src, &decode, &convert, &sink_element])
        .ok()?;
    gst::Element::link_many([&src, &decode]).ok()?;
    gst::Element::link_many([&convert, &sink_element]).ok()?;

    // decodebin has no static source pad: link the first video pad it
    // produces to the converter.
    let convert_sink = convert.static_pad("sink")?;
    decode.connect_pad_added(move |_, pad| {
        if convert_sink.is_linked() {
            return;
        }
        let caps = pad.query_caps(None);
        if caps.can_intersect(&gst::Caps::builder("video/x-raw").build()) {
            let _ = pad.link(&convert_sink);
        }
    });

    let weak: glib::SendWeakRef<FrameStream> = stream.downgrade().into();
    let sample_weak = weak.clone();
    let sample_generation = generation.clone();
    let new_sample = move |sink: &gst_app::AppSink| -> Result<gst::FlowSuccess, gst::FlowError> {
        if let Some(frame) = pull_frame(sink, &sample_generation, false) {
            deliver(&sample_weak, frame);
        }
        Ok(gst::FlowSuccess::Ok)
    };
    let preroll_weak = weak;
    let preroll_generation = generation;
    let new_preroll = move |sink: &gst_app::AppSink| -> Result<gst::FlowSuccess, gst::FlowError> {
        if let Some(frame) = pull_frame(sink, &preroll_generation, true) {
            deliver(&preroll_weak, frame);
        }
        Ok(gst::FlowSuccess::Ok)
    };
    let callbacks = gst_app::AppSinkCallbacks::builder()
        .new_sample(new_sample)
        .new_preroll(new_preroll)
        .build();
    sink.set_callbacks(callbacks);

    Some((pipeline, sink))
}

/// Pull one sample and copy its pixels. `None` covers every reason the sample
/// cannot become a picture: no buffer, unknown caps, or a seek that landed
/// between the pull starting and the sample arriving.
fn pull_frame(sink: &gst_app::AppSink, generation: &AtomicU64, preroll: bool) -> Option<FrameData> {
    let generation_before = generation.load(Ordering::Acquire);
    let sample = if preroll {
        sink.pull_preroll()
    } else {
        sink.pull_sample()
    };
    let sample = sample.ok()?;
    if generation.load(Ordering::Acquire) != generation_before {
        return None;
    }
    let buffer = sample.buffer()?;
    let caps = sample.caps()?;
    let info = gst_video::VideoInfo::from_caps(caps).ok()?;
    let pts = buffer.pts()?;
    let pts_us = match sample.segment().map(|segment| segment.to_stream_time(pts)) {
        Some(gst::GenericFormattedValue::Time(Some(time))) => time.useconds() as i64,
        _ => pts.useconds() as i64,
    };
    let map = buffer.map_readable().ok()?;
    let stride = *info.stride().first()? as usize;
    let width = i32::try_from(info.width()).ok()?;
    let height = i32::try_from(info.height()).ok()?;
    if stride == 0 || width <= 0 || height <= 0 {
        return None;
    }
    let offset = *info.offset().first().unwrap_or(&0);
    let end = offset.checked_add(stride.checked_mul(height as usize)?)?;
    let pixels = map.as_slice();
    if pixels.len() < end {
        return None;
    }
    Some(FrameData {
        bytes: pixels[offset..end].to_vec(),
        stride,
        width,
        height,
        pts_us,
        generation: generation_before,
    })
}

/// Hand a pulled frame to the main context that owns the stream.
fn deliver(stream: &glib::SendWeakRef<FrameStream>, frame: FrameData) {
    let stream = stream.clone();
    glib::idle_add_once(move || {
        if let Some(stream) = stream.upgrade() {
            stream.imp().present(frame);
        }
    });
}

fn empty_paintable() -> gdk::Paintable {
    static EMPTY_PIXEL: [u8; 4] = [0; 4];
    let bytes = glib::Bytes::from_static(&EMPTY_PIXEL);
    gdk::MemoryTexture::new(1, 1, GDK_FORMAT, &bytes, 4).upcast()
}

/// The preview's video stream: a [`FrameStream`] when GStreamer can decode
/// here, otherwise `gtk4::MediaFile` so the editor still works on installs
/// without the video stack.
pub(super) fn open_preview_stream(path: Option<&Path>) -> MediaStream {
    if frame_stream_available() {
        return match path {
            Some(path) => FrameStream::for_path(path).upcast(),
            None => FrameStream::new().upcast(),
        };
    }
    match path {
        Some(path) => MediaFile::for_filename(path).upcast(),
        None => MediaFile::new().upcast(),
    }
}

/// Point `stream` at `path`, whether it is a [`FrameStream`] or a
/// `gtk4::MediaFile`.
pub(super) fn set_stream_path(stream: &MediaStream, path: Option<&Path>) {
    if let Some(stream) = stream.downcast_ref::<FrameStream>() {
        stream.set_path(path);
    } else if let Some(file) = stream.downcast_ref::<MediaFile>() {
        file.set_file(path.map(gtk4::gio::File::for_path).as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// Play a real clip and check that every frame reaches `notify::timestamp`
    /// at its own presentation time, then that an accurate seek settles on the
    /// exact frame it asked for.
    ///
    /// Run with:
    /// `APEXSHOT_FRAME_STREAM_CLIP=<mp4> cargo test --release --lib \
    ///  frame_stream_presents_every_frame_at_its_pts -- --ignored --nocapture \
    ///  --test-threads=1`
    #[test]
    #[ignore = "needs APEXSHOT_FRAME_STREAM_CLIP and a live GTK"]
    fn frame_stream_presents_every_frame_at_its_pts() {
        let Ok(clip) = std::env::var("APEXSHOT_FRAME_STREAM_CLIP") else {
            eprintln!("skipped: APEXSHOT_FRAME_STREAM_CLIP is not set");
            return;
        };
        if !frame_stream_available() {
            eprintln!("skipped: GStreamer or one of the pipeline elements is unavailable");
            return;
        }
        if let Err(error) = gtk4::init() {
            eprintln!("skipped: GTK did not initialize: {error}");
            return;
        }
        let clip = PathBuf::from(clip);
        let probed = probe_frame_times(&clip);
        assert!(
            probed.len() > 4,
            "the clip needs at least five video frames, found {}",
            probed.len()
        );

        let stream = FrameStream::for_path(&clip);
        let stream: MediaStream = stream.upcast();

        // Record every timestamp notification, starting with the preroll
        // frame. The base stream's timestamp starts at 0, so a first frame at
        // 0 never notifies; seed that frame from the prepared stream so the
        // list covers it too.
        let recorded: std::rc::Rc<RefCell<Vec<(i64, Instant)>>> = Default::default();
        let timestamp = stream.connect_notify_local(Some("timestamp"), {
            let recorded = recorded.clone();
            move |stream, _| {
                recorded
                    .borrow_mut()
                    .push((stream.timestamp(), Instant::now()));
            }
        });

        // Wait for the first preroll to prepare the stream.
        let prepared_loop = glib::MainLoop::new(None, false);
        let timed_out = std::rc::Rc::new(Cell::new(false));
        let prepared = stream.connect_notify_local(Some("prepared"), {
            let main_loop = prepared_loop.clone();
            move |stream, _| {
                if stream.is_prepared() {
                    main_loop.quit();
                }
            }
        });
        run_loop(&prepared_loop, Duration::from_secs(20), &timed_out);
        stream.disconnect(prepared);
        assert!(
            !timed_out.get() && stream.is_prepared(),
            "the stream never prepared"
        );
        {
            let mut recorded = recorded.borrow_mut();
            if recorded.last().map(|(pts, _)| *pts) != Some(stream.timestamp()) {
                recorded.push((stream.timestamp(), Instant::now()));
            }
        }

        let play_loop = glib::MainLoop::new(None, false);
        let ended = std::rc::Rc::new(Cell::new(false));
        let timed_out = std::rc::Rc::new(Cell::new(false));
        let ended_handler = stream.connect_notify_local(Some("ended"), {
            let main_loop = play_loop.clone();
            let ended = ended.clone();
            move |stream, _| {
                if stream.is_ended() {
                    ended.set(true);
                    main_loop.quit();
                }
            }
        });
        stream.play();
        run_loop(&play_loop, Duration::from_secs(60), &timed_out);
        stream.disconnect(timestamp);
        stream.disconnect(ended_handler);
        assert!(!timed_out.get(), "playback did not reach the end");
        assert!(ended.get(), "the stream never reported the end of playback");

        let recorded = recorded.borrow().clone();
        let first = recorded.first().expect("at least one presented frame").0;
        let presented: Vec<i64> = recorded.iter().map(|(pts, _)| pts - first).collect();
        let probed_first = *probed.first().expect("a probed first frame");
        let probed: Vec<i64> = probed.iter().map(|pts| pts - probed_first).collect();

        println!(
            "frames: presented {}, probed {}",
            presented.len(),
            probed.len()
        );
        let mut mismatches = 0;
        for index in 0..presented.len().max(probed.len()) {
            match (presented.get(index), probed.get(index)) {
                (Some(presented), Some(probed)) if (presented - probed).abs() <= 1 => {}
                (presented, probed) => {
                    mismatches += 1;
                    if mismatches <= 20 {
                        eprintln!(
                            "mismatch at {index}: presented {presented:?}, probed {probed:?}"
                        );
                    }
                }
            }
        }
        println!("mismatches: {mismatches}");
        let mut previous = None;
        for (index, (pts, at)) in recorded.iter().enumerate() {
            let relative = pts - first;
            let late_ms = (at.duration_since(recorded[0].1)).as_secs_f64() * 1000.0
                - relative as f64 / 1000.0;
            println!("frame {index}: pts {relative} us, lateness {late_ms:.2} ms");
            assert!(
                previous.is_none_or(|previous| *pts > previous),
                "frame timestamps must be strictly increasing (frame {index})"
            );
            previous = Some(*pts);
        }
        assert_eq!(
            presented.len(),
            probed.len(),
            "every frame must be presented exactly once"
        );
        assert_eq!(mismatches, 0, "presented frames must match the probed ones");

        // Seek to the fifth frame while paused and check the frame it settles
        // on is the one that was asked for.
        let target = first + presented[4];
        stream.pause();
        let seek_loop = glib::MainLoop::new(None, false);
        let timed_out = std::rc::Rc::new(Cell::new(false));
        let seeking = stream.connect_notify_local(Some("seeking"), {
            let main_loop = seek_loop.clone();
            move |stream, _| {
                if !stream.is_seeking() {
                    main_loop.quit();
                }
            }
        });
        // The seek can also settle through the timestamp update itself when
        // the preroll lands before the seeking notification is dispatched.
        let timestamp = stream.connect_notify_local(Some("timestamp"), {
            let main_loop = seek_loop.clone();
            move |stream, _| {
                if !stream.is_seeking() && stream.timestamp() == target {
                    main_loop.quit();
                }
            }
        });
        stream.seek(target);
        run_loop(&seek_loop, Duration::from_secs(20), &timed_out);
        stream.disconnect(seeking);
        stream.disconnect(timestamp);
        assert!(!timed_out.get(), "the seek never settled");
        assert!(!stream.is_seeking(), "the seek stayed in progress");
        let landed = stream.timestamp();
        println!("seek to {target} us landed on {landed} us");
        assert!(
            (landed - target).abs() <= 1,
            "an accurate seek must settle on the requested frame: asked {target} us, got {landed} us"
        );
    }

    fn run_loop(main_loop: &glib::MainLoop, limit: Duration, timed_out: &Cell<bool>) {
        let guard = glib::timeout_add_local(limit, {
            let main_loop = main_loop.clone();
            let timed_out = timed_out.clone();
            move || {
                timed_out.set(true);
                main_loop.quit();
                // Stay installed: `run_loop` removes the source after the
                // loop returns, whether it fired or not.
                glib::ControlFlow::Continue
            }
        });
        main_loop.run();
        guard.remove();
    }

    /// Independent frame list from ffprobe, in microseconds.
    fn probe_frame_times(clip: &Path) -> Vec<i64> {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "frame=best_effort_timestamp_time",
                "-of",
                "csv=p=0",
            ])
            .arg(clip)
            .output()
            .expect("ffprobe must run");
        assert!(
            output.status.success(),
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            // The first row can carry an empty trailing field, and a row may
            // grow another column on some ffprobe builds; the timestamp is
            // always the first one.
            .filter_map(|line| line.split(',').next()?.trim().parse::<f64>().ok())
            .map(|seconds| (seconds * 1_000_000.0).round() as i64)
            .collect()
    }
}
