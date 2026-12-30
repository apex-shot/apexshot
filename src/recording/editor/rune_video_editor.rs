//! Opt-in Rune frontend for single-source MP4 edits.
//! Build with rune-video-editor and select APEXSHOT_VIDEO_EDITOR_BACKEND=rune.
//! Keep the project and export formats owned by the recording editor.
mod timeline;
mod view;

use super::{ffmpeg, project, sound_peaks, AudioMode, VideoEditState};
use crate::capture::editor::rune_image_editor::{self as image_editor, theme, transport, widgets};
use rune::{
    App, AppSpec, FileDialogOptions, Key, KeyEvent, Player, PlayerState, ThumbnailPrecision,
    Thumbnails, Titlebar, Tx, Waker,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

pub(super) fn selected() -> bool {
    std::env::var("APEXSHOT_VIDEO_EDITOR_BACKEND").is_ok_and(|s| s.eq_ignore_ascii_case("rune"))
}

fn supported(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
}

pub(super) fn open(path: Option<PathBuf>) -> anyhow::Result<()> {
    // Never show or export raw footage in place of a saved edit (especially redactions).
    if let Some(path) = path.as_ref() {
        if project::load_project(path).is_some() {
            return super::window::open_with_path(path.clone());
        }
    }
    let spec = AppSpec {
        min_size: Some((980.0, 560.0)),
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(|s: &mut Editor, wake| {
            s.wake = Some(wake);
            if let Some(path) = s.initial.take() {
                s.load(path);
            }
        }),
        ..AppSpec::without_init("ApexShot Video Editor", (1560.0, 900.0), view::workspace)
    };
    App::new(spec)
        .with_state(Editor {
            initial: path,
            wallpapers: image_editor::load_wallpapers(),
            ..Default::default()
        })
        .titlebar(Titlebar::new(56.0).own_frame(true).controls(false))
        .run();
    Ok(())
}

#[derive(Default)]
struct Editor {
    initial: Option<PathBuf>,
    wake: Option<Waker>,
    loading: Option<mpsc::Receiver<anyhow::Result<VideoEditState>>>,
    clip: Option<Clip>,
    export: Option<Export>,
    status: String,
    canvas: [f32; 2],
    width: f32,
    wallpapers: Vec<image_editor::Wallpaper>,
    expanded: bool,
    resized: bool,
}

struct Clip {
    model: VideoEditState,
    player: Player,
    // The ruler spans the original recording, even outside the kept range.
    source_time: f64,
    strip: Thumbnails,
    peaks: Option<sound_peaks::Peaks>,
    waveform: Option<rune::Pixels>,
    measuring: Option<mpsc::Receiver<Option<sound_peaks::Peaks>>>,
    drag: Option<timeline::Drag>,
    wallpaper: Option<rune::Pixels>,
    decoding: Option<mpsc::Receiver<Option<rune::Pixels>>>,
    last_frame: Option<(PlayerState, usize, f64, bool)>,
}

struct Export {
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<anyhow::Result<PathBuf>>>,
}

impl Drop for Export {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.cancel.store(true, Ordering::Release);
            let _ = worker.join();
        }
    }
}

fn background<T: Send + 'static>(
    wake: Waker,
    work: impl FnOnce() -> T + Send + 'static,
) -> mpsc::Receiver<T> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        if send.send(work()).is_ok() {
            wake();
        }
    });
    receive
}

impl Editor {
    fn load(&mut self, path: PathBuf) {
        if self.export.is_some() || self.loading.is_some() {
            return;
        }
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if let Some(c) = &self.clip {
            c.player.pause();
        }
        self.status = "Opening recording…".into();
        self.loading = Some(background(wake, move || {
            anyhow::ensure!(supported(&path), "Choose an MP4 recording");
            anyhow::ensure!(
                project::load_project(&path).is_none(),
                "Open this saved project in the default editor"
            );
            let meta = ffmpeg::probe_metadata(&std::path::absolute(&path)?)?;
            anyhow::ensure!(
                meta.duration_seconds.is_finite() && meta.duration_seconds > 0.0,
                "Recording has no playable duration"
            );
            Ok(VideoEditState::new(meta))
        }));
    }

    fn wallpaper(&mut self, index: usize) {
        let (Some(c), Some(wake), Some(tile)) = (
            &mut self.clip,
            self.wake.clone(),
            self.wallpapers.get(index),
        ) else {
            return;
        };
        let path = tile.path.clone();
        c.model.background = super::model::VideoBackground::Wallpaper(path.clone());
        c.wallpaper = Some(tile.pixels.clone());
        c.decoding = Some(background(wake, move || {
            image_editor::wallpaper_pixels(&path)
        }));
    }

    fn choose(&mut self, tx: &mut Tx) {
        tx.open_file(
            FileDialogOptions::default().filter("MP4 video", &["mp4"]),
            |s: &mut Editor, result, _: &mut Tx| match result {
                Ok(Some(path)) => s.load(path),
                Err(e) => s.status = format!("Open failed: {e}"),
                _ => {}
            },
        );
    }

    fn export_dialog(&mut self, tx: &mut Tx) {
        if let Some(export) = &self.export {
            export.cancel.store(true, Ordering::Release);
            self.status = "Cancelling export…".into();
            return;
        }
        let Some(c) = &self.clip else { return };
        c.player.pause();
        let options = FileDialogOptions {
            title: "Export video".into(),
            file_name: c
                .model
                .export_path()
                .file_name()
                .map(|s| s.to_string_lossy().into_owned()),
            confirm_label: Some("Export".into()),
            ..Default::default()
        }
        .filter("MP4 video", &["mp4"]);
        tx.save_file(options, |s: &mut Editor, result, _: &mut Tx| match result {
            Ok(Some(path)) => s.start_export(path),
            Err(e) => s.status = format!("Export failed: {e}"),
            _ => {}
        });
    }

    fn start_export(&mut self, mut path: PathBuf) {
        if self.export.is_some() || self.loading.is_some() {
            return;
        }
        let (Some(c), Some(wake)) = (&self.clip, self.wake.clone()) else {
            return;
        };
        if !supported(&path) {
            path.set_extension("mp4");
        }
        if path.symlink_metadata().is_ok() {
            self.status = "Choose a new file name to avoid replacing an existing file".into();
            return;
        }
        let model = c.model.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        self.status = "Exporting MP4…".into();
        self.export = Some(Export {
            cancel,
            worker: Some(thread::spawn(move || {
                let result = ffmpeg::export_edited_to_cancellable(&model, path, Some(&flag));
                wake();
                result
            })),
        });
    }
}

impl Clip {
    fn new(model: VideoEditState, wake: Waker) -> Self {
        let path = model.metadata.path.clone();
        let player = Player::file(path.clone());
        player.set_waker(wake.clone());
        player.preload();
        let duration = model.metadata.duration_seconds;
        let count = (duration.ceil() as usize).clamp(8, 32);
        let strip = Thumbnails::request(player.source().clone())
            .times((0..count).map(|i| (i as f64 + 0.5) * duration / count as f64))
            .precision(ThumbnailPrecision::NearestKeyframe)
            .max_size(160)
            .waker(wake.clone())
            .start();
        let measuring = model
            .metadata
            .has_audio
            .then(|| background(wake, move || sound_peaks::measure_peaks(&path)));
        Self {
            model,
            player,
            strip,
            measuring,
            source_time: 0.0,
            peaks: None,
            waveform: None,
            drag: None,
            wallpaper: None,
            decoding: None,
            last_frame: None,
        }
    }

    fn seek(&mut self, at: f64) {
        self.player.pause();
        self.source_time = at.clamp(0.0, self.model.metadata.duration_seconds);
        self.player.seek(self.source_time);
    }

    fn toggle(&mut self, tx: &mut Tx) {
        if self.player.is_playing() {
            self.player.pause();
            return;
        }
        if self.source_time < self.model.trim_start_seconds
            || self.source_time >= self.model.trim_end_seconds
        {
            self.seek(self.model.trim_start_seconds);
        }
        self.player.play();
        tx.request_poll();
    }

    fn mute(&mut self, muted: bool) {
        self.model.audio_mode = if muted {
            AudioMode::Muted
        } else {
            AudioMode::Unchanged
        };
        self.player.set_muted(muted);
    }
}

fn poll(s: &mut Editor, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = std::mem::take(&mut s.resized);
    if let Some(result) = s.loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
        changed = true;
        s.loading = None;
        match result {
            Ok(model) => {
                s.clip = Some(Clip::new(model, s.wake.clone().unwrap()));
                s.status.clear();
            }
            Err(e) => s.status = e.to_string(),
        }
    }
    if let Some(export) = &mut s.export {
        if export.worker.as_ref().is_some_and(|job| job.is_finished()) {
            s.status = match export.worker.take().unwrap().join() {
                Ok(Ok(path)) => format!("Saved {}", path.display()),
                Ok(Err(e)) => format!("Export: {e}"),
                Err(_) => "Export worker stopped".into(),
            };
            changed = true;
            s.export = None;
        } else {
            tx.wake_after(Duration::from_millis(100));
        }
    }
    if let Some(c) = &mut s.clip {
        if let Some(peaks) = c.measuring.as_ref().and_then(|rx| rx.try_recv().ok()) {
            changed = true;
            c.measuring = None;
            c.peaks = peaks;
            c.waveform = None;
        }
        if let Some(peaks) = &c.peaks {
            let width = s.width.round() as u32;
            if width > 0 && c.waveform.as_ref().map(|p| p.size().0) != Some(width) {
                c.waveform = Some(timeline::draw_peaks(
                    peaks,
                    c.model.metadata.duration_seconds,
                    width,
                ));
            }
        }
        if let Some(pixels) = c.decoding.as_ref().and_then(|rx| rx.try_recv().ok()) {
            c.decoding = None;
            changed = true;
            if let Some(pixels) = pixels {
                c.wallpaper = Some(pixels);
            } else if matches!(
                c.model.background,
                super::model::VideoBackground::Wallpaper(_)
            ) {
                c.model.background = super::model::VideoBackground::None;
                s.status = "Could not load wallpaper".into();
            }
        }
        if c.player.is_playing() && !c.player.is_seeking() {
            c.source_time = c.player.time();
            if c.source_time >= c.model.trim_end_seconds {
                c.seek(c.model.trim_end_seconds);
            }
        } else if matches!(c.player.state(), PlayerState::Ended) {
            c.source_time = c.model.trim_end_seconds;
        }
        let frame = (
            c.player.state(),
            c.strip.completed(),
            c.source_time,
            c.player.is_seeking(),
        );
        changed |= c.last_frame.as_ref() != Some(&frame);
        c.last_frame = Some(frame);
        if c.player.is_playing() || c.player.is_seeking() {
            tx.wake_after(Duration::from_millis(16));
        }
    }
    changed
}

fn on_key(s: &mut Editor, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(c) = &mut s.clip else { return false };
    let frame = 1.0 / c.model.metadata.export_frame_rate();
    match &ev.key {
        Key::Text(k) if k == " " => c.toggle(tx),
        Key::Left => c.seek(c.source_time - frame),
        Key::Right => c.seek(c.source_time + frame),
        _ => return false,
    }
    true
}
