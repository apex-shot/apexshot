//! Opt-in Rune frontend for single-source MP4 edits.
//! Build with rune-video-editor and select APEXSHOT_VIDEO_EDITOR_BACKEND=rune.
//! Keep the project and export formats owned by the recording editor.
mod crop;
mod cursor;
mod fills;
mod frame;
mod menus;
mod sequence;
mod session;
mod timeline;
mod view;

use super::{ffmpeg, project, sound_peaks, AudioMode, VideoEditState};
use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::capture::editor::rune_image_editor::{self as image_editor, theme, transport, widgets};
use gtk4::cairo::{Context, Format, ImageSurface};
use rune::{
    App, AppSpec, FileDialogOptions, Key, KeyEvent, Pixels, Player, PlayerState,
    ThumbnailPrecision, Thumbnails, Titlebar, Tx, Waker,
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

fn raster(width: u32, height: u32, paint: impl FnOnce(&Context)) -> Option<Pixels> {
    let mut surface = ImageSurface::create(Format::ARgb32, width as i32, height as i32).ok()?;
    let cr = Context::new(&surface).ok()?;
    paint(&cr);
    drop(cr);
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let image = cairo_argb_to_rgba_image(width, height, stride, data.as_ref());
    Some(Pixels::from_rgba(width, height, image.into_raw()))
}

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
        if session::read(path).is_err() {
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
    frame: frame::Picker,
    menus: menus::Menus,
    fill: Option<image_editor::fill::Fill>,
    crop: Option<crop::Crop>,
    canvas: [f32; 2],
    width: f32,
    wallpapers: Vec<image_editor::Wallpaper>,
    expanded: bool,
    resized: bool,
}

struct Clip {
    model: VideoEditState,
    tool: view::Tool,
    autosave: session::Autosave,
    output: menus::Output,
    cursor_tiles: Vec<(super::model::CursorTheme, rune::Pixels)>,
    player: Player,
    // The source strip spans the full recording, even outside the kept range.
    source_time: f64,
    strip: Thumbnails,
    peaks: Option<sound_peaks::Peaks>,
    waveform: Option<rune::Pixels>,
    measuring: Option<mpsc::Receiver<Option<sound_peaks::Peaks>>>,
    drag: Option<timeline::Drag>,
    playing: Option<usize>,
    wallpaper: Option<rune::Pixels>,
    custom_image: Option<(PathBuf, mpsc::Receiver<Option<Pixels>>)>,
    gradient: Option<fills::GradientPreview>,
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
        if self.export.is_some()
            || self.loading.is_some()
            || self.crop.is_some()
            || self.frame.open
            || self.fill.is_some()
            || self.menus.open.is_some()
            || !self.flush()
        {
            return;
        }
        let Some(wake) = self.wake.clone() else {
            return;
        };
        if let Some(c) = &mut self.clip {
            c.pause();
        }
        self.status = "Opening recording…".into();
        self.loading = Some(background(wake, move || {
            anyhow::ensure!(supported(&path), "Choose an MP4 recording");
            let meta = ffmpeg::probe_metadata(&std::path::absolute(&path)?)?;
            anyhow::ensure!(
                meta.duration_seconds.is_finite()
                    && meta.duration_seconds > 0.0
                    && meta.width >= 2
                    && meta.height >= 2,
                "Recording has no playable duration"
            );
            let mut model = VideoEditState::new(meta);
            session::restore(&mut model)?;
            Ok(model)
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
        c.custom_image = None;
        let path = tile.path.clone();
        c.model.background = super::model::VideoBackground::Wallpaper(path.clone());
        c.wallpaper = Some(tile.pixels.clone());
        c.decoding = Some(background(wake, move || {
            image_editor::wallpaper_pixels(&path)
        }));
    }

    fn save(&mut self, _tx: &mut Tx) {
        if self.loading.is_some() || self.export.is_some() {
            return;
        }
        let Some(c) = &mut self.clip else { return };
        if c.custom_image.is_some() {
            return;
        }
        self.status = match c.autosave.persist(&mut c.model, true) {
            Ok(()) => "Project saved".into(),
            Err(e) => format!("Save failed: {e}"),
        };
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
        let Some(c) = &mut self.clip else { return };
        if c.custom_image.is_some() {
            return;
        }
        c.pause();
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
        if c.custom_image.is_some() {
            return;
        }
        if !supported(&path) {
            path.set_extension("mp4");
        }
        if path.symlink_metadata().is_ok() {
            self.status = "Choose a new file name to avoid replacing an existing file".into();
            return;
        }
        let mut model = c.model.clone();
        model.quality = c.output.quality;
        model.dimension_preset = c.output.size;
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
        let path = model.footage_path();
        let player = Player::file(path.clone());
        player.set_waker(wake.clone());
        player.set_volume(model.sound.volume as f32);
        player.preload();
        let duration = model.metadata.duration_seconds;
        let count = (duration.ceil() as usize).clamp(8, 32);
        let strip = Thumbnails::request(player.source().clone())
            .times((0..count).map(|i| (i as f64 + 0.5) * duration / count as f64))
            .precision(ThumbnailPrecision::NearestKeyframe)
            .max_size(160)
            .waker(wake.clone())
            .start();
        let decoding = if let super::model::VideoBackground::Wallpaper(path) = &model.background {
            let path = path.clone();
            Some(background(wake.clone(), move || {
                image_editor::wallpaper_pixels(&path)
            }))
        } else {
            None
        };
        let measuring = model
            .metadata
            .has_audio
            .then(|| background(wake, move || sound_peaks::measure_peaks(&path)));
        let mut clip = Self {
            cursor_tiles: cursor::thumbnails(&model),
            tool: view::Tool::Appearance,
            autosave: session::Autosave::new(&model),
            output: menus::Output::new(&model),
            model,
            player,
            strip,
            measuring,
            source_time: 0.0,
            peaks: None,
            waveform: None,
            drag: None,
            playing: None,
            wallpaper: None,
            custom_image: None,
            gradient: None,
            decoding,
            last_frame: None,
        };
        if clip.model.project_sync.baseline().is_some() {
            clip.seek_edit(clip.model.playhead_seconds);
        }
        clip
    }

    fn mute(&mut self, muted: bool) {
        self.model.audio_mode = if muted {
            AudioMode::Muted
        } else {
            AudioMode::Unchanged
        };
        self.sync_audio();
    }
}

fn poll(s: &mut Editor, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = std::mem::take(&mut s.resized);
    if let Some(result) = s.loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
        changed = true;
        s.loading = None;
        match result {
            Ok(model) => {
                s.frame = frame::Picker::default();
                s.menus = Default::default();
                s.crop = None;
                s.fill = None;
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
                s.status = "Could not preview this wallpaper. Choose a different fill.".into();
            }
        }
        changed |= c.poll_background(&mut s.status);
        c.tick();
        if let Err(e) = c.autosave.poll(&mut c.model, tx) {
            s.status = format!("Not saved: {e}");
            changed = true;
        }
        let frame = (
            c.player.state(),
            c.strip.completed(),
            c.source_time,
            c.player.is_seeking(),
        );
        changed |= c.last_frame.as_ref() != Some(&frame);
        c.last_frame = Some(frame);
        if c.playing.is_some() || c.player.is_seeking() {
            tx.wake_after(Duration::from_millis(16));
        }
    }
    changed
}

fn on_key(s: &mut Editor, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.menus.open.is_some() {
        if ev.key == Key::Escape {
            s.menus.open = None;
            return true;
        }
        return false;
    }
    if s.fill.is_some() {
        if ev.key == Key::Escape {
            s.fill = None;
            return true;
        }
        return false;
    }
    if s.frame.open {
        if ev.key == Key::Escape {
            s.frame.open = false;
            return true;
        }
        return false;
    }
    if s.crop.is_some() {
        match ev.key {
            Key::Escape => s.crop = None,
            Key::Enter => s.apply_crop(),
            _ => return false,
        }
        return true;
    }
    if ev.mods.cmd && matches!(&ev.key,Key::Text(k) if k.eq_ignore_ascii_case("o")) {
        s.choose(tx);
        return true;
    }
    if ev.mods.cmd && matches!(&ev.key,Key::Text(k) if k.eq_ignore_ascii_case("s")) {
        s.save(tx);
        return true;
    }
    let Some(c) = &mut s.clip else { return false };
    let frame = 1.0 / c.model.metadata.export_frame_rate();
    match &ev.key {
        Key::Text(k) if k == " " => c.toggle(tx),
        Key::Left => c.seek_edit(c.model.playhead_seconds - frame),
        Key::Right => c.seek_edit(c.model.playhead_seconds + frame),
        Key::Escape => {
            c.model.set_add_zoom_tool(false);
            c.model.selected_zoom = None;
        }
        Key::Text(k) if k.eq_ignore_ascii_case("s") && !ev.mods.cmd && !ev.mods.alt => c.split(),
        Key::Delete | Key::Backspace => {
            if c.model.selected_zoom.is_some() {
                c.model.remove_selected_zoom();
            } else {
                c.keep(false);
            }
        }
        _ => return false,
    }
    true
}
