//! Rune frontend for single-source MP4 edits, built by default with
//! rune-video-editor. APEXSHOT_VIDEO_EDITOR_BACKEND=gtk opens the GTK editor.
//! Keep the project and export formats owned by the recording editor.
mod audio;
mod context;
mod crop;
mod cursor;
mod dialogs;
mod export;
mod fills;
mod frame;
mod menus;
mod redact;
mod scanlane;
mod sequence;
mod session;
mod timeline;
mod view;
mod webcam_ui;
mod zoom;

use super::{
    ffmpeg, project, sound_peaks, window::sound_player::SoundSync, AudioMode, VideoEditState,
};
use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::capture::editor::rune_image_editor::{
    self as image_editor, modal::ModalHost, theme, transport, widgets,
};
use crate::i18n::tfmt;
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

const BACKEND: &str = "APEXSHOT_VIDEO_EDITOR_BACKEND";

pub(super) fn selected() -> bool {
    !std::env::var(BACKEND).is_ok_and(|s| s.eq_ignore_ascii_case("gtk"))
}

/// Start the full editor on `path` in its own process: its GTK loop cannot run
/// inside this window's.
fn spawn_full_editor(path: &Path) -> std::io::Result<()> {
    let start = |program: &Path| {
        let mut command = std::process::Command::new(program);
        // The Windows video editor is its own executable.
        #[cfg(not(target_os = "windows"))]
        command.arg("video-editor");
        command.arg(path).env(BACKEND, "gtk").spawn()
    };
    let mut child = start(&std::env::current_exe()?).or_else(|error| {
        // A package upgrade can remove the running executable.
        if cfg!(target_os = "windows") {
            Err(error)
        } else {
            start(Path::new("apexshot"))
        }
    })?;
    thread::spawn(move || child.wait());
    Ok(())
}

fn supported(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
}

pub(super) fn open(path: Option<PathBuf>) -> anyhow::Result<()> {
    // Never show or export raw footage in place of a saved edit (especially redactions).
    if let Some(path) = path.as_ref() {
        // `spawn_full_editor` asks for the full editor, however this one was chosen.
        let full = std::env::var(BACKEND).is_ok_and(|s| s.eq_ignore_ascii_case("gtk"));
        if full || session::read(path).is_err() {
            return super::window::open_with_path(path.clone());
        }
    }
    let spec = |size| AppSpec {
        min_size: Some((980.0, 560.0)),
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(|s: &mut Editor, wake| {
            crate::rune_terminate::watch(wake.clone());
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
    #[cfg(target_os = "windows")]
    crate::update::open_windows::register_video_editor(state.initial.as_deref());
    image_editor::run_fitted((1560.0, 900.0), move |size| {
        App::new(spec(size))
            .with_state(state)
            // Without it the desktop cannot tell whose window this is.
            .app_id(crate::app_identity::app_id())
            .on_close_request(dialogs::close_requested)
            .color_scheme(scheme)
            .titlebar(Titlebar::new(56.0).own_frame(true).controls(false))
    });
    #[cfg(target_os = "windows")]
    crate::update::open_windows::unregister();
    Ok(())
}

#[derive(Default)]
struct Editor {
    initial: Option<PathBuf>,
    wake: Option<Waker>,
    /// The recording being opened, with where its media clock starts.
    loading: Option<mpsc::Receiver<anyhow::Result<(VideoEditState, f64)>>>,
    clip: Option<Clip>,
    modals: image_editor::modal::Modals<Editor>,
    /// The next recording was picked by the user, not given at launch.
    opened_by_user: bool,
    /// Replaces `spawn_full_editor` in tests.
    full_editor: Option<fn(&Path) -> std::io::Result<()>>,
    export: Option<export::Job>,
    finished: Option<export::Finished>,
    /// Percent, seconds left, and whether the encode is over.
    exporting_at: (u32, u64, bool),
    codecs: Option<crate::recording::editor::window::export_options::CodecAvailability>,
    probing:
        Option<mpsc::Receiver<crate::recording::editor::window::export_options::CodecAvailability>>,
    status: String,
    frame: frame::Picker,
    menus: menus::Menus,
    fill: Option<image_editor::fill::Fill>,
    crop: Option<crop::Crop>,
    /// The timeline menu a right-click opened.
    context: Option<context::Context>,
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
    /// The finished masks are still fading in.
    settle: Option<scanlane::Settle>,
    /// The detectors the last scan was asked for.
    scan_targets: crate::recording::editor::redaction::ScanTargets,
    draft: Option<redact::Draft>,
    // Shake and tail settings last pushed into the pointer sidecar.
    filters: Option<(f64, f64, Option<f64>, Option<f64>)>,
    cursor_tiles: Vec<(super::model::CursorTheme, rune::Pixels)>,
    player: Player,
    camera: webcam_ui::Camera,
    /// The player's time for the first frame; see `ffmpeg::probe_start_time`.
    media_start: f64,
    // The source strip spans the full recording, even outside the kept range.
    source_time: f64,
    strip: timeline::Filmstrip,
    trimming: bool,
    peaks: Option<sound_peaks::Peaks>,
    waveform: Option<rune::Pixels>,
    measuring: Option<mpsc::Receiver<Option<sound_peaks::Peaks>>>,
    drag: Option<timeline::Drag>,
    /// The timeline's scroll when the drag began.
    pan: f32,
    /// Where the pointer is over the camera lane while a zoom waits to paste.
    paste_hover: Option<f32>,
    /// Where the pointer is over the picture while the Add zoom tool is armed,
    /// as fractions of it.
    aim_hover: Option<(f32, f32)>,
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
            || self.flush().is_err()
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
            let start = ffmpeg::probe_start_time(&model.footage_path());
            Ok((model, start))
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

    /// Load a recording the user picked or dropped.
    fn open_picked(&mut self, path: PathBuf) {
        self.opened_by_user = true;
        self.load(path);
        if self.loading.is_none() {
            self.opened_by_user = false;
        }
    }

    /// Timelines this editor cannot show open in the full editor instead.
    fn open_in_full_editor(&mut self, path: &Path, tx: &mut Tx) {
        let start = self.full_editor.unwrap_or(spawn_full_editor);
        if let Err(e) = start(path) {
            self.status = tfmt(
                "Could not open the classic editor: {message}",
                &[("message", &e.to_string())],
            );
            return;
        }
        // Nothing else is on screen, or this recording is: one editor of it is
        // enough.
        if self
            .clip
            .as_ref()
            .is_none_or(|c| c.model.metadata.path == path)
        {
            self.request_close(tx);
        } else {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.status = tfmt("Opened {name} in the classic editor", &[("name", &name)]);
        }
    }

    fn choose(&mut self, tx: &mut Tx) {
        tx.open_file(
            FileDialogOptions::default().filter("MP4 video", &["mp4"]),
            |s: &mut Editor, result, _: &mut Tx| match result {
                Ok(Some(path)) => s.open_picked(path),
                Err(e) => s.status = format!("Open failed: {e}"),
                _ => {}
            },
        );
    }
}

impl Clip {
    fn new(mut model: VideoEditState, wake: Waker) -> Self {
        let camera = webcam_ui::Camera::open(&mut model);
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
            settle: None,
            scan_targets: Default::default(),
            draft: None,
            filters: None,
            model,
            player,
            camera,
            media_start: 0.0,
            strip,
            trimming: false,
            measuring,
            source_time: 0.0,
            peaks: None,
            waveform: None,
            drag: None,
            pan: 0.0,
            paste_hover: None,
            aim_hover: None,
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
    if crate::rune_terminate::requested() {
        changed = true;
        s.terminate(tx);
    }
    if let Some(result) = s.loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
        changed = true;
        s.loading = None;
        match result {
            // The recording on screen stayed editable while this one loaded,
            // and stays until its edit is written.
            Ok(_) if s.flush().is_err() => s.opened_by_user = false,
            Ok((model, media_start)) => {
                #[cfg(target_os = "windows")]
                if !cfg!(test) {
                    crate::update::open_windows::register_video_editor(Some(&model.metadata.path));
                }
                s.frame = frame::Picker::default();
                s.menus = Default::default();
                s.crop = None;
                s.context = None;
                s.fill = None;
                s.finished = None;
                s.modals = Default::default();
                let mut clip = Clip::new(model, s.wake.clone().unwrap());
                clip.media_start = media_start;
                clip.reseek();
                s.clip = Some(clip);
                s.status.clear();
                let manual = s
                    .clip
                    .as_ref()
                    .is_some_and(|c| !c.model.supports_auto_zoom());
                if std::mem::take(&mut s.opened_by_user) && manual {
                    s.notice_no_pointer();
                }
            }
            Err(e) => {
                s.opened_by_user = false;
                match e.downcast_ref::<session::NeedsFullEditor>() {
                    Some(session::NeedsFullEditor(path)) => s.open_in_full_editor(path, tx),
                    None => s.status = e.to_string(),
                }
            }
        }
    }
    if s.export.as_ref().is_some_and(export::Job::finished) {
        s.finished = s.export.take().map(export::Job::finish);
        #[cfg(target_os = "windows")]
        crate::update::open_windows::set_busy(false);
        changed = true;
    } else if let Some(job) = &s.export {
        let (percent, phase, left) = job.snapshot();
        let now = (percent, left, job.finishing(phase));
        changed |= s.exporting_at != now;
        s.exporting_at = now;
        tx.wake_after(Duration::from_millis(100));
    }
    if let Some((news, limits)) = s.finished.as_mut().map(export::Finished::poll) {
        changed |= news;
        for (limit, almost) in limits {
            s.open_modal(image_editor::cloud_cards::limit(limit, almost));
        }
    }
    changed |= image_editor::cloud_cards::poll(s, tx);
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
        // A zoomed waveform is drawn finer, up to a texture's worth.
        let lanes = (s.width * c.timeline_factor()).round().min(4096.0) as u32;
        if let Some(peaks) = &c.peaks {
            let width = lanes;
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
        if let Some(settle) = c.settle {
            changed = true;
            if settle.done() {
                c.settle = None;
            }
        }
        if c.scanning() || c.settle.is_some() {
            tx.wake_after(Duration::from_millis(33));
        }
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
            let key = (lanes, length.to_bits());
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
        let size = view::frame_size(s.canvas, c);
        let playing = c.playing.is_some();
        let source = c.shown_time().filter(|_| playing).unwrap_or(c.source_time);
        changed |= c.camera.sync(&c.model, source, playing, size);
        if c.camera.waiting() {
            tx.wake_after(Duration::from_millis(33));
        }
        let frame = (c.player.state(), c.source_time, c.player.is_seeking());
        changed |= c.last_frame.as_ref() != Some(&frame);
        c.last_frame = Some(frame);
        if c.playing.is_some() || c.player.is_seeking() {
            tx.wake_after(Duration::from_millis(16));
        }
    }
    changed |= s.poll_empty_scan();
    changed
}

fn on_key(s: &mut Editor, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // A card on top takes the keys.
    if s.modals.is_open() {
        return false;
    }
    // The export card is modal.
    if s.export.is_some() {
        return false;
    }
    if s.context.is_some() {
        if ev.key == Key::Escape {
            s.context = None;
            return true;
        }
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
        Key::Escape if c.model.is_pasting_clip() => {
            c.model.clear_clipboard();
            c.paste_hover = None;
        }
        Key::Escape if c.model.redact.drawing => {
            c.model.redact.drawing = false;
            c.draft = None;
        }
        Key::Escape => {
            c.model.set_add_zoom_tool(false);
            c.model.selected_zoom = None;
            c.clear_picks();
            c.model.webcam_selected_cue = None;
        }
        Key::Text(k) if k.eq_ignore_ascii_case("s") && !ev.mods.cmd && !ev.mods.alt => c.split(),
        Key::Delete | Key::Backspace => {
            let what = if let Some(masks) = c.picked_masks() {
                Some(dialogs::Delete::Masks(masks))
            } else if let Some(selection) = c.model.webcam_selected_cue {
                Some(if selection == webcam_ui::WHOLE_CLIP {
                    dialogs::Delete::Camera
                } else {
                    dialogs::Delete::CameraChange(selection)
                })
            } else if c.audio == Some(audio::Pick::Music) {
                Some(dialogs::Delete::Music)
            } else if let Some(zoom) = c.model.selected_zoom {
                Some(dialogs::Delete::Zoom(zoom))
            } else {
                c.model
                    .selected_segment
                    .filter(|&i| c.model.segments_kept.get(i) == Some(&true))
                    .map(dialogs::Delete::Clip)
            };
            if let Some(what) = what {
                s.confirm_delete(what);
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::redaction::{
        RedactionKind, RedactionMask, RedactionRect, RedactionSpan,
    };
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

    fn runtime() -> Runtime<Editor> {
        let model = VideoEditState::new(VideoMetadata {
            path: "rune-cards-test.mp4".into(),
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
        let mut rt = Runtime::new(state, view::workspace, (1320.0, 806.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    /// An editor on a recording that has an edit it can no longer write.
    fn unsaveable(recording: &session::tests::Recording) -> Runtime<Editor> {
        let clip = Clip::new(recording.open().unwrap(), Arc::new(|| {}));
        let state = Editor {
            clip: Some(clip),
            ..Default::default()
        };
        let mut rt = Runtime::new(state, view::workspace, (1320.0, 806.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.state.clip.as_mut().unwrap().model.background_padding = 12.0;
        // Another window saves the same recording first.
        let mut other = recording.open().unwrap();
        other.background_padding = 34.0;
        session::save(&mut other).unwrap();
        rt
    }

    fn close(rt: &mut Runtime<Editor>) -> bool {
        let response = dialogs::close_requested(&mut rt.state, &mut Tx::default());
        rt.invalidate();
        rt.frame(0.016);
        matches!(response, rune::CloseResponse::Close)
    }

    #[test]
    fn closing_never_drops_an_unwritten_edit_without_asking() {
        let recording = session::tests::Recording::new("close");
        let mut rt = unsaveable(&recording);
        assert!(!close(&mut rt));
        assert!(rt.find("confirm-modal").is_some());
        // Asking again does not stack a second card.
        assert!(!close(&mut rt));
        rt.click("confirm-cancel");
        rt.frame(0.032);
        assert!(rt.find("confirm-modal").is_none());
        assert_eq!(
            rt.state.clip.as_ref().unwrap().model.background_padding,
            12.0
        );

        assert!(!close(&mut rt));
        rt.click("confirm-primary");
        rt.frame(0.048);
        assert!(
            close(&mut rt),
            "a discarded edit no longer holds the window"
        );
        drop(rt);
        assert_eq!(recording.open().unwrap().background_padding, 34.0);
    }

    #[test]
    fn a_recording_that_loads_late_does_not_replace_an_unwritten_edit() {
        let recording = session::tests::Recording::new("late-load");
        let mut rt = unsaveable(&recording);
        let (send, receive) = mpsc::channel();
        send.send(Ok((recording.open().unwrap(), 0.0))).unwrap();
        rt.state.loading = Some(receive);
        poll(&mut rt.state, 0.0, &mut Tx::default());
        assert_eq!(
            rt.state.clip.as_ref().unwrap().model.background_padding,
            12.0
        );
        assert!(rt.state.status.starts_with("Not saved:"));
    }

    thread_local! {
        static HANDED_OVER: std::cell::RefCell<Vec<PathBuf>> = Default::default();
    }

    fn record_hand_over(path: &Path) -> std::io::Result<()> {
        HANDED_OVER.with(|paths| paths.borrow_mut().push(path.to_path_buf()));
        Ok(())
    }

    /// What the editor does when a recording it opened turns out to hold `file`.
    fn load_result(state: &mut Editor, result: anyhow::Result<(VideoEditState, f64)>) {
        let (send, receive) = mpsc::channel();
        send.send(result).unwrap();
        state.loading = Some(receive);
        poll(state, 0.0, &mut Tx::default());
    }

    #[test]
    fn a_project_this_editor_cannot_show_opens_in_the_full_one() {
        let recording = session::tests::Recording::new("hand-over");
        let mut gap = recording.open().unwrap();
        gap.add_cut(2.0);
        gap.set_segment_start(1, 3.0);
        session::save(&mut gap).unwrap();
        let mut state = Editor {
            full_editor: Some(record_hand_over),
            ..Default::default()
        };

        load_result(&mut state, recording.open().map(|m| (m, 0.0)));
        assert_eq!(
            HANDED_OVER.with(|p| p.take()),
            std::slice::from_ref(&recording.0)
        );

        // With another recording on screen, that one stays.
        let other = session::tests::Recording::new("stays");
        state.clip = Some(Clip::new(other.open().unwrap(), Arc::new(|| {})));
        load_result(&mut state, recording.open().map(|m| (m, 0.0)));
        assert_eq!(HANDED_OVER.with(|p| p.take()).len(), 1);
        assert_eq!(state.clip.as_ref().unwrap().model.metadata.path, other.0);
        assert!(state.status.contains("recording.mp4"), "{}", state.status);

        state.full_editor = Some(|_| Err(std::io::ErrorKind::NotFound.into()));
        state.status.clear();
        load_result(&mut state, recording.open().map(|m| (m, 0.0)));
        assert!(!state.status.is_empty());
    }

    #[test]
    fn deleting_a_clip_asks_first() {
        let mut rt = runtime();
        let c = rt.state.clip.as_mut().unwrap();
        c.seek_edit(3.0);
        c.split();
        c.model.selected_segment = Some(1);
        let kept = |rt: &Runtime<Editor>| {
            let model = &rt.state.clip.as_ref().unwrap().model;
            model.segments_kept.iter().filter(|&&kept| kept).count()
        };
        let delete = KeyEvent {
            key: Key::Delete,
            mods: Default::default(),
        };
        for (answer, left) in [("confirm-cancel", 2), ("confirm-primary", 1)] {
            on_key(&mut rt.state, &delete, &mut Tx::default());
            rt.invalidate();
            rt.frame(0.016);
            assert!(rt.find("confirm-modal").is_some());
            assert_eq!(kept(&rt), 2);
            rt.click(answer);
            rt.frame(0.032);
            assert!(rt.find("confirm-modal").is_none());
            assert_eq!(kept(&rt), left);
        }
    }

    #[test]
    fn the_crop_card_applies_on_done_and_discards_on_close() {
        let mut rt = runtime();
        let cropped = |rt: &Runtime<Editor>| {
            let model = &rt.state.clip.as_ref().unwrap().model;
            model.crop.map(|r| (r.width, r.height))
        };
        for (leave, size) in [("crop-close", None), ("crop-done", Some((720, 720)))] {
            rt.click("tool-crop");
            rt.frame(0.016);
            assert!(rt.find("crop-card").is_some());
            rt.click("crop-1:1");
            rt.click(leave);
            rt.frame(0.032);
            assert!(rt.find("crop-card").is_none());
            assert_eq!(cropped(&rt), size);
        }
    }

    /// The window point of `time` on the lane `row` rows below the ruler.
    fn lane(rt: &mut Runtime<Editor>, time: f64, row: f32) -> (f32, f32) {
        // The first layout measures the tracks; the next one draws the lanes.
        for _ in 0..2 {
            rt.invalidate();
            rt.frame(0.016);
        }
        let (x, y) = rt.find("tracks").expect("tracks");
        let width = rt.state.width;
        let mut top = None;
        rt.visit_layout(|node| {
            let [left, up, w, h] = node.rect;
            if (w - width).abs() < 0.6 && (left + w / 2.0 - x).abs() < 0.6 {
                if (up + h / 2.0 - y).abs() < 0.6 {
                    top = Some((left, up));
                }
            }
        });
        let (left, up) = top.expect("tracks rect");
        let model = &rt.state.clip.as_ref().unwrap().model;
        let x = left + (time / model.composition_duration()) as f32 * width;
        (x, up + transport::RULER + transport::ROW * (row + 0.5))
    }

    fn right_click(rt: &mut Runtime<Editor>, time: f64, row: f32) {
        let (x, y) = lane(rt, time, row);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.invalidate();
        rt.frame(0.032);
    }

    fn press(rt: &mut Runtime<Editor>, key: &str) {
        rt.click(key);
        rt.invalidate();
        rt.frame(0.048);
        assert!(rt.find("context-menu").is_none(), "{key} left the menu up");
    }

    fn model(rt: &Runtime<Editor>) -> &VideoEditState {
        &rt.state.clip.as_ref().unwrap().model
    }

    #[test]
    fn the_zoom_menu_edits_the_clip_that_was_right_clicked() {
        let mut rt = runtime();
        let c = rt.state.clip.as_mut().unwrap();
        c.seek_edit(1.0);
        assert!(c
            .model
            .place_manual_zoom_at_playhead((640.0, 360.0))
            .is_some());
        // A 3 s zoom at 1 s leaves a 6 s recording no room for a copy.
        rt.state.clip.as_mut().unwrap().model.selected_zoom = None;
        right_click(&mut rt, 2.0, 1.0);
        press(&mut rt, "menu-duplicate");
        assert_eq!(model(&rt).zoom_clips.len(), 1);
        assert!(rt.state.status.starts_with("No room"));
        let c = rt.state.clip.as_mut().unwrap();
        c.model.set_zoom_range(0, 0.5, 2.0);
        c.model.selected_zoom = None;
        let length = model(&rt).zoom_clips[0].duration();
        let first = model(&rt).zoom_clips[0].start + length / 2.0;

        right_click(&mut rt, first, 1.0);
        for key in [
            "menu-duplicate",
            "menu-copy",
            "menu-cut",
            "menu-hide",
            "menu-delete",
        ] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        assert!(rt.find("menu-paste").is_none());
        assert_eq!(model(&rt).selected_zoom, Some(0));
        press(&mut rt, "menu-hide");
        assert!(model(&rt).zoom_clips[0].hidden);
        right_click(&mut rt, first, 1.0);
        press(&mut rt, "menu-hide");
        assert!(!model(&rt).zoom_clips[0].hidden);

        right_click(&mut rt, first, 1.0);
        press(&mut rt, "menu-duplicate");
        assert_eq!(model(&rt).zoom_clips.len(), 2);
        right_click(&mut rt, first + length, 1.0);
        press(&mut rt, "menu-delete");
        assert_eq!(model(&rt).zoom_clips.len(), 2);
        press(&mut rt, "confirm-primary");
        assert_eq!(model(&rt).zoom_clips.len(), 1);

        // Cut holds the zoom until a click on the empty lane places it.
        right_click(&mut rt, first, 1.0);
        press(&mut rt, "menu-cut");
        assert!(model(&rt).zoom_clips.is_empty());
        assert!(model(&rt).is_pasting_clip());
        let (x, y) = lane(&mut rt, 3.0, 1.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        // Drags are delivered with the next frame.
        rt.invalidate();
        rt.frame(1.0);
        assert_eq!(model(&rt).zoom_clips.len(), 1);
        assert!((model(&rt).zoom_clips[0].start - 3.0).abs() < 0.05);
        assert!(!model(&rt).is_pasting_clip());

        // Copy, then Paste from the menu with the playhead on free lane.
        rt.state.clip.as_mut().unwrap().seek_edit(0.0);
        right_click(&mut rt, 3.0 + length / 2.0, 1.0);
        press(&mut rt, "menu-copy");
        right_click(&mut rt, 3.0 + length / 2.0, 1.0);
        press(&mut rt, "menu-paste");
        assert_eq!(model(&rt).zoom_clips.len(), 2);

        // Empty camera lane has no menu.
        right_click(&mut rt, 5.9, 1.0);
        assert!(rt.find("context-menu").is_none());
    }

    #[test]
    fn the_video_menu_mutes_and_deletes_the_clip_under_the_pointer() {
        let mut rt = runtime();
        let c = rt.state.clip.as_mut().unwrap();
        c.seek_edit(3.0);
        c.split();
        c.model.selected_segment = None;
        right_click(&mut rt, 4.0, 0.0);
        assert_eq!(model(&rt).selected_segment, Some(1));
        press(&mut rt, "menu-mute");
        assert!(model(&rt).segment_is_muted(1) && !model(&rt).segment_is_muted(0));
        right_click(&mut rt, 4.0, 0.0);
        press(&mut rt, "menu-mute");
        assert!(!model(&rt).segment_is_muted(1));

        right_click(&mut rt, 4.0, 0.0);
        assert!(on_key(
            &mut rt.state,
            &KeyEvent {
                key: Key::Escape,
                mods: Default::default(),
            },
            &mut Tx::default(),
        ));
        rt.invalidate();
        rt.frame(0.05);
        assert!(rt.find("context-menu").is_none());

        right_click(&mut rt, 4.0, 0.0);
        press(&mut rt, "menu-delete");
        assert_eq!(model(&rt).segments_kept, [true, true]);
        press(&mut rt, "confirm-primary");
        assert_eq!(model(&rt).segments_kept, [true, false]);
        // The last clip cannot go.
        right_click(&mut rt, 1.0, 0.0);
        rt.click("menu-delete");
        assert_eq!(model(&rt).segments_kept, [true, false]);
    }

    #[test]
    fn a_zoomed_timeline_scrolls_and_still_hits_what_is_drawn() {
        let mut rt = runtime();
        let c = rt.state.clip.as_mut().unwrap();
        c.seek_edit(3.0);
        c.split();
        c.seek_edit(0.0);
        // Twice as close: 3 s of the 6 s recording on screen.
        c.model.timeline_scale = 100.0 / 7.0;
        let view = |rt: &Runtime<Editor>| {
            let width = rt.state.width;
            rt.state.clip.as_ref().unwrap().timeline_view(width)
        };
        let (x, y) = lane(&mut rt, 0.0, 0.0);
        let width = rt.state.width;
        assert!((view(&rt).content - 2.0 * width).abs() < 1.0);
        assert_eq!(view(&rt).offset, 0.0);

        // A wheel notch scrolls toward later footage.
        rt.wheel_xy(x + width / 2.0, y, 0.0, -width / 2.0);
        rt.invalidate();
        rt.frame(0.1);
        assert!((view(&rt).offset - width / 2.0).abs() < 1.0);
        // 1.5 s is at the left edge now, so three quarters across the screen is
        // 3.75 s, inside the second clip. Fitted, that spot would be 4.5 s.
        rt.state.clip.as_mut().unwrap().model.selected_segment = None;
        right_click(&mut rt, 4.5, 0.0);
        assert_eq!(model(&rt).selected_segment, Some(1));
        press(&mut rt, "menu-mute");

        // Dragging the scrollbar to its end shows the last 3 s.
        let (bar_x, bar_y) = rt.find("timeline-scrollbar").expect("scrollbar");
        rt.pointer_down(bar_x, bar_y);
        rt.pointer_move(bar_x + width, bar_y);
        rt.invalidate();
        rt.frame(0.2);
        rt.pointer_up(bar_x + width, bar_y);
        rt.invalidate();
        rt.frame(0.3);
        assert!((view(&rt).offset - width).abs() < 1.0);
        // The bar took the drag; the lane under it picked nothing.
        assert!(rt.state.clip.as_ref().unwrap().audio.is_none());

        // Seeking out of view brings the playhead back on screen.
        rt.state.clip.as_mut().unwrap().seek_edit(0.5);
        assert!(model(&rt).timeline_scroll_seconds < 0.5);

        // Fitted again, there is nothing to scroll.
        rt.state.clip.as_mut().unwrap().model.timeline_scale = 0.0;
        rt.invalidate();
        rt.frame(0.4);
        assert!(rt.find("timeline-scrollbar").is_none());
        assert_eq!(view(&rt).offset, 0.0);
    }

    #[test]
    fn an_imported_camera_clip_gets_layouts_a_lane_and_confirmed_deletes() {
        use crate::recording::editor::webcam::CameraLayout;
        let folder = std::env::temp_dir().join(format!("apexshot-camera-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let camera = folder.join("camera.mp4");
        let made = ffmpeg::ffmpeg_command()
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=30",
            ])
            .args(["-t", "2", "-pix_fmt", "yuv420p"])
            .arg(&camera)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            assert!(std::env::var_os("APEXSHOT_REQUIRE_MEDIA_TESTS").is_none());
            return;
        }

        let mut rt = runtime();
        rt.click("webcam-tab");
        assert!(rt.find("webcam-import").is_some());
        let clip = rt.state.clip.as_mut().unwrap();
        clip.install_camera(camera.clone()).unwrap();
        rt.invalidate();
        rt.frame(0.02);
        assert_eq!(model(&rt).webcam_clip.as_ref(), Some(&camera));
        for key in [
            "webcam-add-change",
            "webcam-remove",
            "webcam-size",
            "webcam-mirror",
        ] {
            assert!(rt.find(key).is_some(), "{key}");
        }

        // A split shrinks the screen; the other controls follow the layout.
        press(&mut rt, "layout-split");
        let layouts = |rt: &Runtime<Editor>| model(rt).webcam_layouts.clone().unwrap();
        assert_eq!(layouts(&rt).default_layout, CameraLayout::SplitScreen);
        assert!(rt.find("webcam-split-auto").is_some());
        let clip = rt.state.clip.as_ref().unwrap();
        assert!(clip.camera.screen(&clip.model).is_some());

        rt.state.clip.as_mut().unwrap().seek_edit(3.0);
        press(&mut rt, "webcam-add-change");
        assert_eq!(layouts(&rt).cues.len(), 1);
        assert_eq!(model(&rt).webcam_selected_cue, Some(0));
        press(&mut rt, "layout-screen");
        assert_eq!(layouts(&rt).cues[0].layout, CameraLayout::ScreenOnly);
        assert_eq!(layouts(&rt).default_layout, CameraLayout::SplitScreen);

        // The project keeps the camera and stays openable here.
        let saved = model(&rt).to_project();
        assert_eq!(saved.webcam_clip.as_ref(), Some(&camera));
        assert!(session::supported(&saved));

        press(&mut rt, "webcam-delete-change");
        assert_eq!(layouts(&rt).cues.len(), 1);
        press(&mut rt, "confirm-primary");
        assert!(layouts(&rt).cues.is_empty());

        // The camera lane sits under the zoom lane and offers removal.
        right_click(&mut rt, 1.0, 2.0);
        press(&mut rt, "menu-delete");
        assert!(model(&rt).webcam_clip.is_some());
        press(&mut rt, "confirm-primary");
        assert!(model(&rt).webcam_clip.is_none());
        assert!(rt.find("webcam-import").is_some());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_recorded_camera_can_be_replaced_but_not_removed() {
        use crate::recording::editor::sidecar::{PointerSidecar, WebcamTrack};

        let folder = std::env::temp_dir().join(format!("apexshot-recorded-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let video = folder.join("recording.mp4");
        let sidecar_path = PointerSidecar::sidecar_path(&video);
        std::fs::create_dir_all(sidecar_path.parent().unwrap()).unwrap();
        let track = format!("recorded-{}.webcam.mp4", std::process::id());
        let recorded = sidecar_path.with_file_name(&track);
        let imported = folder.join("imported.mp4");
        let made = ffmpeg::ffmpeg_command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=30",
            ])
            .args(["-t", "2", "-pix_fmt", "yuv420p"])
            .arg(&imported)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            assert!(std::env::var_os("APEXSHOT_REQUIRE_MEDIA_TESTS").is_none());
            return;
        }
        std::fs::copy(&imported, &recorded).unwrap();
        let mut sidecar: PointerSidecar = serde_json::from_str(
            r#"{"version":2,"t0_monotonic_us":0,"region":{"x":0,"y":0,"w":1280,"h":720},
                "pointer":[],"clicks":[]}"#,
        )
        .unwrap();
        sidecar.webcam = Some(WebcamTrack {
            file: track,
            width: 320,
            height: 240,
            duration: 2.0,
            w: 0.2,
            h: 0.2,
            ..Default::default()
        });
        sidecar.write(&sidecar_path).unwrap();

        let footage = VideoEditState::new(VideoMetadata {
            path: video.clone(),
            width: 1280,
            height: 720,
            duration_seconds: 6.0,
            file_size_bytes: 0,
            frame_rate: 30.0,
            has_audio: false,
        });
        let state = Editor {
            clip: Some(Clip::new(footage, Arc::new(|| {}))),
            ..Default::default()
        };
        let mut rt = Runtime::new(state, view::workspace, (1320.0, 806.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.click("webcam-tab");
        press(&mut rt, "webcam-settings");
        assert!(rt.find("webcam-replace").is_some());
        assert!(rt.find("webcam-remove").is_none());

        // Neither the Delete key nor the camera lane offers to remove it.
        let delete = KeyEvent {
            key: Key::Delete,
            mods: Default::default(),
        };
        on_key(&mut rt.state, &delete, &mut Tx::default());
        rt.invalidate();
        rt.frame(0.064);
        assert!(rt.find("confirm-modal").is_none());
        right_click(&mut rt, 1.0, 2.0);
        assert!(rt.find("context-menu").is_none());

        // An imported clip can be removed, which brings the recorded one back.
        let clip = rt.state.clip.as_mut().unwrap();
        clip.install_camera(imported.clone()).unwrap();
        rt.invalidate();
        rt.frame(0.08);
        press(&mut rt, "webcam-remove");
        press(&mut rt, "confirm-primary");
        assert!(model(&rt).webcam_clip.is_none());
        let clip = rt.state.clip.as_ref().unwrap();
        assert_eq!(clip.camera.model.track_path(), Some(recorded.clone()));

        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(&recorded);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_redact_menu_makes_trims_and_deletes_masks() {
        let mut rt = runtime();
        rt.click("redact-tab");
        right_click(&mut rt, 1.0, 2.0);
        for key in [
            "menu-draw",
            "menu-scan-all",
            "menu-scan-faces",
            "menu-scan-text",
        ] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        press(&mut rt, "menu-draw");
        assert!(model(&rt).redact.drawing);

        let c = rt.state.clip.as_mut().unwrap();
        c.model.redact.drawing = false;
        c.model.redactions.push(RedactionMask {
            kind: RedactionKind::Manual,
            spans: vec![RedactionSpan {
                start: 0.0,
                end: 6.0,
                rect: RedactionRect {
                    left: 0.1,
                    top: 0.1,
                    right: 0.4,
                    bottom: 0.4,
                },
            }],
        });
        let span = |rt: &Runtime<Editor>| {
            let s = model(rt).redactions[0].spans[0];
            (s.start, s.end)
        };
        assert_eq!(span(&rt), (0.0, 6.0));
        rt.state.clip.as_mut().unwrap().seek_edit(1.0);
        right_click(&mut rt, 3.0, 2.0);
        press(&mut rt, "menu-mask-start");
        assert!((span(&rt).0 - 1.0).abs() < 0.05);
        rt.state.clip.as_mut().unwrap().seek_edit(4.0);
        right_click(&mut rt, 3.0, 2.0);
        press(&mut rt, "menu-mask-end");
        assert!((span(&rt).1 - 4.0).abs() < 0.05);
        right_click(&mut rt, 3.0, 2.0);
        press(&mut rt, "menu-delete");
        assert_eq!(model(&rt).redactions.len(), 1);
        press(&mut rt, "confirm-primary");
        assert!(model(&rt).redactions.is_empty());
    }
}
