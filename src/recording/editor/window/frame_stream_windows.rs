// The Windows preview stream: decodes frames with the bundled ffmpeg and
// presents them through a `gtk4::MediaStream` + `GdkPaintable` subclass, so the
// shared editor's preview, timeline and crop dialog run unchanged.

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::MediaStream;
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const GDK_FORMAT: gdk::MemoryFormat = gdk::MemoryFormat::R8g8b8a8;
const STREAM_FPS: f64 = 30.0;
const MAX_DECODE_WIDTH: u32 = 1280;

struct FrameData {
    bytes: Vec<u8>,
    width: i32,
    height: i32,
    pts_us: i64,
    generation: u64,
    duration_us: i64,
}

enum WorkerMessage {
    Frame(FrameData),
    Ended(u64),
}

struct Worker {
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn stop(&mut self) {
        if let Ok(mut slot) = self.child.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn decode_size(width: u32, height: u32) -> (u32, u32) {
    let width = width.max(2);
    let height = height.max(2);
    if width <= MAX_DECODE_WIDTH {
        (width & !1, height & !1)
    } else {
        let scale = MAX_DECODE_WIDTH as f64 / f64::from(width);
        let w = ((f64::from(width) * scale) as u32) & !1;
        let h = ((f64::from(height) * scale) as u32) & !1;
        (w.max(2), h.max(2))
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_loop(
    mut stdout: ChildStdout,
    width: u32,
    height: u32,
    start_seconds: f64,
    playing: bool,
    generation: u64,
    duration_us: i64,
    sender: mpsc::Sender<WorkerMessage>,
) {
    let frame_len = width as usize * height as usize * 4;
    let step_us = (1_000_000.0 / STREAM_FPS) as i64;
    let base_us = (start_seconds.max(0.0) * 1_000_000.0).round() as i64;
    let mut index: i64 = 0;
    loop {
        let mut bytes = vec![0u8; frame_len];
        if stdout.read_exact(&mut bytes).is_err() {
            break;
        }
        let pts_us = base_us + index * step_us;
        index += 1;
        if sender
            .send(WorkerMessage::Frame(FrameData {
                bytes,
                width: width as i32,
                height: height as i32,
                pts_us,
                generation,
                duration_us,
            }))
            .is_err()
        {
            return;
        }
        if !playing {
            break;
        }
    }
    if playing {
        let _ = sender.send(WorkerMessage::Ended(generation));
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FrameStream {
        source: RefCell<Option<PathBuf>>,
        texture: RefCell<Option<gdk::Texture>>,
        width: Cell<i32>,
        height: Cell<i32>,
        prepared: Cell<bool>,
        playing: Cell<bool>,
        timestamp_us: Cell<i64>,
        duration_us: Cell<i64>,
        generation: Arc<AtomicU64>,
        worker: RefCell<Option<Worker>>,
        receiver: RefCell<Option<Arc<Mutex<mpsc::Receiver<WorkerMessage>>>>>,
        poller: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FrameStream {
        const NAME: &'static str = "ApexShotWindowsFrameStream";
        type Type = super::FrameStream;
        type ParentType = MediaStream;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for FrameStream {
        fn dispose(&self) {
            if let Some(source) = self.poller.borrow_mut().take() {
                source.remove();
            }
            self.stop_worker();
        }
    }

    impl MediaStreamImpl for FrameStream {
        fn play(&self) -> bool {
            if self.source.borrow().is_none() {
                return false;
            }
            if self.playing.get() {
                return true;
            }
            self.playing.set(true);
            let started = self.start_worker(false);
            if !started {
                self.playing.set(false);
                return false;
            }
            true
        }

        fn pause(&self) {
            if !self.playing.get() {
                return;
            }
            self.playing.set(false);
            self.stop_worker();
        }

        fn seek(&self, timestamp: i64) {
            let stream = self.obj();
            let timestamp = timestamp.max(0);
            self.timestamp_us.set(timestamp);
            if self.source.borrow().is_none() {
                stream.seek_failed();
                return;
            }
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.stop_worker();
            stream.update(timestamp);
            if !self.start_worker(true) {
                stream.seek_failed();
            }
            if self.playing.get() {
                // Streaming playback restarts on its own; the seek settles
                // with the next frame notification.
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
        fn stop_worker(&self) {
            if let Some(mut worker) = self.worker.borrow_mut().take() {
                worker.stop();
            }
        }

        fn start_worker(&self, _seeking: bool) -> bool {
            let Some(path) = self.source.borrow().clone() else {
                return false;
            };
            self.stop_worker();
            self.ensure_poller();
            let generation = self.generation.load(Ordering::SeqCst);
            let (sender, receiver) = mpsc::channel();
            let start_seconds = self.timestamp_us.get() as f64 / 1_000_000.0;
            let playing = self.playing.get();
            let metadata = match super::super::ffmpeg::probe_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => return false,
            };
            let (width, height) = decode_size(metadata.width, metadata.height);
            let duration_us = (metadata.duration_seconds * 1_000_000.0).round() as i64;
            self.duration_us.set(duration_us);
            let mut command = super::super::ffmpeg::ffmpeg_command();
            command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if playing {
                command.arg("-re");
            }
            command
                .args(["-ss", &format!("{:.3}", start_seconds.max(0.0))])
                .arg("-i")
                .arg(&path)
                .arg("-an")
                .args([
                    "-vf",
                    &format!("fps={STREAM_FPS},scale={width}:{height},setsar=1"),
                ]);
            if !playing {
                command.args(["-frames:v", "1"]);
            }
            command
                .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(_) => return false,
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                return false;
            };
            let slot = Arc::new(Mutex::new(Some(child)));
            let thread_slot = slot.clone();
            let thread = match std::thread::Builder::new()
                .name("apexshot-preview-decode".into())
                .spawn(move || {
                    decode_loop(
                        stdout,
                        width,
                        height,
                        start_seconds,
                        playing,
                        generation,
                        duration_us,
                        sender,
                    );
                    if let Ok(mut slot) = thread_slot.lock() {
                        if let Some(mut child) = slot.take() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                }) {
                Ok(thread) => thread,
                Err(_) => {
                    if let Ok(mut slot) = slot.lock() {
                        if let Some(mut child) = slot.take() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                    return false;
                }
            };
            *self.receiver.borrow_mut() = Some(Arc::new(Mutex::new(receiver)));
            *self.worker.borrow_mut() = Some(Worker {
                child: slot,
                thread: Some(thread),
            });
            true
        }

        fn ensure_poller(&self) {
            if self.poller.borrow().is_some() {
                return;
            }
            let weak = self.obj().downgrade();
            let source = glib::timeout_add_local(Duration::from_millis(16), move || {
                let Some(stream) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                stream.imp().drain_messages();
                glib::ControlFlow::Continue
            });
            *self.poller.borrow_mut() = Some(source);
        }

        fn drain_messages(&self) {
            let Some(receiver) = self.receiver.borrow().clone() else {
                return;
            };
            let Ok(receiver) = receiver.lock() else {
                return;
            };
            loop {
                match receiver.try_recv() {
                    Ok(WorkerMessage::Frame(frame)) => self.present(frame),
                    Ok(WorkerMessage::Ended(generation)) => {
                        if generation == self.generation.load(Ordering::SeqCst) {
                            let stream = self.obj();
                            if stream.is_loop() {
                                self.timestamp_us.set(0);
                                self.generation.fetch_add(1, Ordering::SeqCst);
                                self.playing.set(true);
                                self.start_worker(true);
                            } else if self.prepared.get() && !stream.is_ended() {
                                stream.stream_ended();
                                self.playing.set(false);
                            }
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
        }

        fn present(&self, frame: FrameData) {
            if frame.generation != self.generation.load(Ordering::SeqCst) {
                return;
            }
            let stream = self.obj();
            if !self.prepared.get() {
                self.prepared.set(true);
                stream.stream_prepared(false, true, true, frame.duration_us);
            }
            let bytes = glib::Bytes::from_owned(frame.bytes);
            let texture = gdk::MemoryTexture::new(
                frame.width,
                frame.height,
                GDK_FORMAT,
                &bytes,
                frame.width as usize * 4,
            );
            let resized = self.width.get() != frame.width || self.height.get() != frame.height;
            self.width.set(frame.width);
            self.height.set(frame.height);
            self.texture.replace(Some(texture.upcast()));
            self.timestamp_us.set(frame.pts_us);
            stream.update(frame.pts_us);
            if resized {
                stream.invalidate_size();
            }
            stream.invalidate_contents();
            if stream.is_seeking() {
                stream.seek_success();
            }
        }

        pub(super) fn set_path(&self, path: Option<&Path>) {
            let stream = self.obj();
            if stream.is_seeking() {
                stream.seek_failed();
            }
            if self.playing.get() {
                self.playing.set(false);
                stream.pause();
            }
            if self.prepared.get() {
                self.prepared.set(false);
                stream.stream_unprepared();
            }
            self.stop_worker();
            self.generation.fetch_add(1, Ordering::SeqCst);
            *self.receiver.borrow_mut() = None;
            self.texture.replace(None);
            self.width.set(0);
            self.height.set(0);
            self.timestamp_us.set(0);
            self.duration_us.set(0);
            *self.source.borrow_mut() = path.map(Path::to_path_buf);
            stream.invalidate_size();
            stream.invalidate_contents();
            if path.is_some() {
                self.start_worker(true);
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
    fn new() -> Self {
        glib::Object::builder().build()
    }
}

fn empty_paintable() -> gdk::Paintable {
    static EMPTY_PIXEL: [u8; 4] = [0; 4];
    let bytes = glib::Bytes::from_static(&EMPTY_PIXEL);
    gdk::MemoryTexture::new(1, 1, GDK_FORMAT, &bytes, 4).upcast()
}

pub(super) fn open_preview_stream(path: Option<&Path>) -> MediaStream {
    let stream = FrameStream::new();
    stream.imp().set_path(path);
    stream.upcast()
}

pub(super) fn set_stream_path(stream: &MediaStream, path: Option<&Path>) {
    if let Some(stream) = stream.downcast_ref::<FrameStream>() {
        stream.imp().set_path(path);
    }
}
