//! Opt-in Rune frontend for single-source MP4 edits.
//! Build with rune-video-editor and select APEXSHOT_VIDEO_EDITOR_BACKEND=rune.
//! Keep the project and export formats owned by the recording editor.
mod audio;
mod crop;
mod cursor;
mod export;
mod fills;
mod frame;
mod menus;
mod redact;
mod sequence;
mod session;
mod timeline;
mod view;

use super::{
    ffmpeg, project, sound_peaks, window::sound_player::SoundSync, AudioMode, VideoEditState,
};
use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::capture::editor::rune_image_editor::{self as image_editor, theme, transport, widgets};
use gtk4::cairo::{Context, Format, ImageSurface};
use rune::{
    App, AppSpec, FileDialogOptions, Key, KeyEvent, Pixels, Player, PlayerState, Titlebar, Tx,
    Waker,
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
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
    let spec = |size| AppSpec {
        min_size: Some((980.0, 560.0)),
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(|s: &mut Editor, wake| {
            s.wake = Some(wake);
            if let Some(path) = s.initial.take() {
                s.load(path);
            }
        }),
        ..AppSpec::without_init("ApexShot Video Editor", size, view::workspace)
    };
    let state = Editor {
        initial: path,
        wallpapers: image_editor::load_wallpapers(),
        forced_dark: crate::config::load_config().forced_dark_theme(),
        ..Default::default()
    };
    let scheme = image_editor::color_scheme(state.forced_dark);
    image_editor::run_fitted((1560.0, 900.0), move |size| {
        App::new(spec(size))
            .with_state(state)
            .color_scheme(scheme)
            .titlebar(Titlebar::new(56.0).own_frame(true).controls(false))
    });
    Ok(())
}

#[derive(Default)]
struct Editor {
    initial: Option<PathBuf>,
    wake: Option<Waker>,
    loading: Option<mpsc::Receiver<anyhow::Result<VideoEditState>>>,
    clip: Option<Clip>,
    export: Option<export::Job>,
    finished: Option<export::Finished>,
    exporting_at: (u32, u64),
    codecs: Option<crate::recording::editor::window::export_options::CodecAvailability>,
    probing:
        Option<mpsc::Receiver<crate::recording::editor::window::export_options::CodecAvailability>>,
    status: String,
    frame: frame::Picker,
    menus: menus::Menus,
    fill: Option<image_editor::fill::Fill>,
    crop: Option<crop::Crop>,
    /// Settings → General → Theme; `None` follows the desktop.
    forced_dark: Option<bool>,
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
    output: export::Output,
    sound: SoundSync,
    music: Option<audio::Music>,
    /// The sound clip whose controls the inspector shows.
    audio: Option<audio::Pick>,
    scan: Option<redact::Scan>,
    draft: Option<redact::Draft>,
    // Shake and tail settings last pushed into the pointer sidecar.
    filters: Option<(f64, f64, Option<f64>, Option<f64>)>,
    cursor_tiles: Vec<(super::model::CursorTheme, rune::Pixels)>,
    player: Player,
    // The source strip spans the full recording, even outside the kept range.
    source_time: f64,
    strip: timeline::Filmstrip,
    trimming: bool,
    peaks: Option<sound_peaks::Peaks>,
    waveform: Option<rune::Pixels>,
    measuring: Option<mpsc::Receiver<Option<sound_peaks::Peaks>>>,
    drag: Option<timeline::Drag>,
    playing: Option<usize>,
    wallpaper: Option<rune::Pixels>,
    custom_image: Option<(PathBuf, mpsc::Receiver<Option<Pixels>>)>,
    gradient: Option<fills::GradientPreview>,
    decoding: Option<mpsc::Receiver<Option<rune::Pixels>>>,
    last_frame: Option<(PlayerState, f64, bool)>,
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
            || self.menus.choice.is_some()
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
}

impl Clip {
    fn new(model: VideoEditState, wake: Waker) -> Self {
        let path = model.footage_path();
        let player = Player::file(path.clone());
        player.set_waker(wake.clone());
        player.set_volume(model.sound.volume as f32);
        player.preload();
        let strip =
            timeline::Filmstrip::new(path.clone(), model.metadata.duration_seconds, wake.clone());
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
            output: export::Output::new(&model),
            sound: SoundSync::new(),
            music: None,
            audio: None,
            scan: None,
            draft: None,
            filters: None,
            model,
            player,
            strip,
            trimming: false,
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
                s.finished = None;
                s.clip = Some(Clip::new(model, s.wake.clone().unwrap()));
                s.status.clear();
            }
            Err(e) => s.status = e.to_string(),
        }
    }
    if s.export.as_ref().is_some_and(export::Job::finished) {
        s.finished = s.export.take().map(export::Job::finish);
        changed = true;
    } else if let Some(job) = &s.export {
        let (percent, _, left) = job.snapshot();
        changed |= s.exporting_at != (percent, left);
        s.exporting_at = (percent, left);
        tx.wake_after(Duration::from_millis(100));
    }
    changed |= s.finished.as_mut().is_some_and(export::Finished::poll);
    if let Some(found) = s.probing.as_ref().and_then(|rx| rx.try_recv().ok()) {
        s.codecs = Some(found);
        s.probing = None;
        changed = true;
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
        changed |= c.strip.poll();
        changed |= c.poll_scan();
        changed |= c.poll_background(&mut s.status);
        let settings = c.model.cursor;
        let filters = (
            settings.remove_shake_threshold,
            settings.stop_movement_in_last_part_ms,
            settings.loop_position_before_end_ms,
            c.model
                .ordered_placed_segments()
                .last()
                .map(|segment| segment.2),
        );
        if c.filters != Some(filters) {
            c.filters = Some(filters);
            c.model.sync_sidecar_cursor_filters();
            changed = true;
        }
        if let Some(wake) = s.wake.clone() {
            changed |= c.poll_music(wake);
        }
        if let Some(music) = &mut c.music {
            let length = c.model.composition_duration();
            let key = (s.width.round() as u32, length.to_bits());
            if let (Some(peaks), true) = (&music.peaks, key.0 > 0) {
                if music.waveform.as_ref().map(|w| w.0) != Some(key) {
                    music.waveform = Some((key, timeline::draw_music(peaks, length, key.0)));
                    changed = true;
                }
            }
        }
        c.tick();
        c.sync_mix();
        if let Err(e) = c.autosave.poll(&mut c.model, tx) {
            s.status = format!("Not saved: {e}");
            changed = true;
        }
        let frame = (c.player.state(), c.source_time, c.player.is_seeking());
        changed |= c.last_frame.as_ref() != Some(&frame);
        c.last_frame = Some(frame);
        if c.playing.is_some() || c.player.is_seeking() {
            tx.wake_after(Duration::from_millis(16));
        }
    }
    changed
}

fn on_key(s: &mut Editor, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // The export card is modal.
    if s.export.is_some() {
        return false;
    }
    if s.finished.is_some() {
        if ev.key == Key::Escape {
            s.finished = None;
            return true;
        }
        return false;
    }
    if s.menus.choice.is_some() {
        if ev.key == Key::Escape {
            s.menus.choice = None;
            return true;
        }
        return false;
    }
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
    if ev.mods.cmd {
        if let Key::Text(k) = &ev.key {
            let z = k.eq_ignore_ascii_case("z");
            if z || k.eq_ignore_ascii_case("y") {
                let redacting =
                    c.tool == view::Tool::Redact && c.model.redact.can_undo() && !c.scanning();
                return if z && !ev.mods.shift && redacting {
                    c.model.undo_redaction_edit();
                    true
                } else if z && !ev.mods.shift {
                    c.model.undo_zoom_edit()
                } else {
                    c.model.redo_zoom_edit()
                };
            }
        }
    }
    let frame = 1.0 / c.model.metadata.export_frame_rate();
    match &ev.key {
        Key::Text(k) if k == " " => c.toggle(tx),
        Key::Left => c.seek_edit(c.model.playhead_seconds - frame),
        Key::Right => c.seek_edit(c.model.playhead_seconds + frame),
        Key::Escape if c.trimming => c.toggle_trim(),
        Key::Escape if c.scanning() => c.cancel_scan(),
        Key::Escape if c.model.redact.drawing => {
            c.model.redact.drawing = false;
            c.draft = None;
        }
        Key::Escape => {
            c.model.set_add_zoom_tool(false);
            c.model.selected_zoom = None;
            c.clear_picks();
        }
        Key::Text(k) if k.eq_ignore_ascii_case("s") && !ev.mods.cmd && !ev.mods.alt => c.split(),
        Key::Delete | Key::Backspace => {
            if c.delete_picked_redaction() {
            } else if c.audio == Some(audio::Pick::Music) {
                c.model.sound.background_file = None;
                c.audio = None;
            } else if c.model.selected_zoom.is_some() {
                c.model.remove_selected_zoom();
            } else {
                c.keep(false);
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::VideoMetadata;
    use rune::{Env, Runtime};
    use std::sync::Arc;

    #[test]
    fn sound_camera_and_export_controls_lay_out_headlessly() {
        let model = VideoEditState::new(VideoMetadata {
            path: "rune-panels-test.mp4".into(),
            width: 1280,
            height: 720,
            duration_seconds: 6.0,
            file_size_bytes: 0,
            frame_rate: 30.0,
            has_audio: true,
        });
        let state = Editor {
            clip: Some(Clip::new(model, Arc::new(|| {}))),
            ..Default::default()
        };
        let mut rt = Runtime::new(state, view::workspace, (1560.0, 900.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.click("redact-tab");
        for key in [
            "scan-all",
            "scan-faces",
            "scan-text",
            "draw-mask",
            "redact-look",
        ] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        assert!(rt.find("fader-master").is_none());
        rt.state
            .clip
            .as_mut()
            .unwrap()
            .pick_sound(audio::Pick::Voice(0));
        rt.invalidate();
        rt.frame(0.016);
        for key in ["fader-master", "meter-voice", "mic-Podcast", "music-file"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        rt.click("camera-tab");
        for key in ["camera-blur", "reset-camera"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        rt.click("export");
        for key in [
            "resolution",
            "frame-rate",
            "codec",
            "hardware",
            "export-copy",
            "export-file",
        ] {
            assert!(rt.find(key).is_some(), "{key}");
        }
    }
}
