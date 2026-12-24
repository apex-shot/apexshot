use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::{ContentFit, Picture};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::mpsc;
use std::time::{Duration, UNIX_EPOCH};

/// The selection sentinel for the camera layer itself (rather than a cue).
pub(super) const WEBCAM_CAMERA_SELECTION: usize = usize::MAX;

const WEBCAM_LAYOUTS: [(crate::recording::editor::webcam::CameraLayout, &str); 5] = [
    (
        crate::recording::editor::webcam::CameraLayout::CameraOverlay,
        "Camera bubble on the screen.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::SplitScreen,
        "Put the screen and camera side by side.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::CameraCutout,
        "Set the camera person on the screen.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::FullscreenCamera,
        "Fill the frame with the camera.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::ScreenOnly,
        "Show the screen on its own.",
    ),
];

#[derive(Clone)]
pub(super) struct WebcamBindings {
    pub(super) state: Arc<Mutex<VideoEditState>>,
    pub(super) webcam: Rc<crate::recording::editor::webcam::WebcamModel>,
    pub(super) on_change: Rc<dyn Fn()>,
    pub(super) pause: PausePlayback,
}

impl WebcamBindings {
    pub(super) fn new(
        state: Arc<Mutex<VideoEditState>>,
        webcam: Rc<crate::recording::editor::webcam::WebcamModel>,
        on_change: Rc<dyn Fn()>,
        pause: PausePlayback,
    ) -> Self {
        Self {
            state,
            webcam,
            on_change,
            pause,
        }
    }

    pub(super) fn update_settings(&self, change: &dyn Fn(&mut crate::recording::editor::webcam::LayerSettings)) {
        let mut settings = self.webcam.settings().unwrap_or_default();
        change(&mut settings);
        let settings = settings.clamped();
        self.webcam.set_settings(settings);
        let mut guard = self.state.lock().unwrap();
        guard.webcam_settings = Some(settings);
        guard.webcam_layouts = Some(self.webcam.layouts());
    }

    pub(super) fn update_layouts(&self, change: &dyn Fn(&mut crate::recording::editor::webcam::LayoutSettings)) {
        let mut layouts = self.webcam.layouts();
        change(&mut layouts);
        let layouts = layouts.clamped();
        self.webcam.set_layouts(layouts.clone());
        let mut guard = self.state.lock().unwrap();
        guard.webcam_layouts = Some(layouts);
        if let Some(settings) = self.webcam.settings() {
            guard.webcam_settings = Some(settings);
        }
        drop(guard);
        (self.on_change)();
    }

    pub(super) fn choose_clip(&self, anchor: &Button) {
        let window = anchor.root().and_then(|root| root.downcast::<Window>().ok());
        let chooser = FileChooserNative::new(
            Some(&t("Choose camera clip")),
            window.as_ref(),
            FileChooserAction::Open,
            Some(&t("Select")),
            Some(&t("Cancel")),
        );
        let filter = FileFilter::new();
        filter.set_name(Some(&t("Video")));
        filter.add_mime_type("video/*");
        for pattern in ["*.mp4", "*.webm", "*.mov", "*.mkv", "*.m4v"] {
            filter.add_pattern(pattern);
        }
        chooser.set_filter(&filter);
        let bindings = self.clone();
        chooser.connect_response(move |chooser, response| {
            let path = (response == ResponseType::Accept)
                .then(|| chooser.file().and_then(|file| file.path()))
                .flatten();
            chooser.hide();
            if let Some(path) = path {
                bindings.install_clip(path);
            }
        });
        chooser.show();
    }

    /// Load a camera clip. A first import resets the layout; a replacement
    /// keeps the user's settings and layout cues where the new clip can carry
    /// them.
    pub(super) fn install_clip(&self, path: PathBuf) {
        let replacing = self.webcam.has_track();
        let previous_settings = self.webcam.settings();
        let previous_layouts = self.webcam.layouts();
        let previous_cue = self.state.lock().unwrap().webcam_selected_cue;
        let (footage, seconds) = {
            let mut guard = self.state.lock().unwrap();
            guard.webcam_clip = Some(path.clone());
            if !replacing {
                guard.webcam_settings = None;
                guard.webcam_layouts = None;
                guard.webcam_selected_cue = None;
            }
            (guard.footage_path(), guard.metadata.duration_seconds)
        };
        self.webcam.load_clip(Some(&footage), &path, seconds);
        if replacing && self.webcam.has_track() {
            if let Some(settings) = previous_settings {
                self.webcam.set_settings(settings);
            }
            self.webcam.set_layouts(previous_layouts.clone());
            let mut guard = self.state.lock().unwrap();
            guard.webcam_settings = self.webcam.settings();
            guard.webcam_layouts = Some(self.webcam.layouts());
            let count = self.webcam.layouts().cues.len();
            if previous_cue == Some(WEBCAM_CAMERA_SELECTION) {
                guard.webcam_selected_cue = previous_cue;
            } else if previous_cue.is_some_and(|index| index >= count) {
                guard.webcam_selected_cue = None;
            } else if previous_cue.is_some() {
                guard.webcam_selected_cue = previous_cue;
            }
        }
        (self.on_change)();
    }

    pub(super) fn remove_clip(&self) {
        let (footage, seconds) = {
            let mut guard = self.state.lock().unwrap();
            guard.webcam_clip = None;
            guard.webcam_settings = None;
            guard.webcam_layouts = None;
            guard.webcam_selected_cue = None;
            (guard.footage_path(), guard.metadata.duration_seconds)
        };
        self.webcam.load(Some(&footage), seconds);
        (self.on_change)();
    }

    pub(super) fn confirm_remove_clip(&self, anchor: &impl IsA<Widget>) {
        let Some(parent) = anchor
            .root()
            .and_then(|root| root.downcast::<gtk4::ApplicationWindow>().ok())
        else {
            self.remove_clip();
            return;
        };
        let bindings = self.clone();
        super::dialogs::confirm_action(
            &parent,
            &t("Remove camera clip?"),
            &t("The camera clip is removed from this project. Your original files stay intact."),
            true,
            move || bindings.remove_clip(),
        );
    }

    pub(super) fn select_camera(&self) {
        (self.pause)();
        {
            let mut guard = self.state.lock().unwrap();
            clear_layer(&mut guard);
            guard.selected_tool = EditorTool::Timeline;
            guard.webcam_selected_cue = Some(WEBCAM_CAMERA_SELECTION);
        }
        (self.on_change)();
    }

    pub(super) fn select_cue(&self, index: usize) {
        let Some(cue) = self.webcam.layouts().cues.get(index).copied() else {
            return;
        };
        (self.pause)();
        {
            let mut guard = self.state.lock().unwrap();
            clear_layer(&mut guard);
            guard.selected_tool = EditorTool::Timeline;
            guard.playhead_seconds = cue.at;
            guard.webcam_selected_cue = Some(index);
        }
        (self.on_change)();
    }

    pub(super) fn add_cue(&self) {
        (self.pause)();
        let at = self.state.lock().unwrap().playhead_seconds.max(0.0);
        let layouts = self.webcam.layouts();
        if layouts.cues.iter().any(|cue| (cue.at - at).abs() < 0.05) {
            return;
        }
        let layout = layouts.default_layout;
        let selected = Rc::new(Cell::new(None));
        let selected_set = selected.clone();
        self.update_layouts(&|layouts| {
            layouts.cues.push(crate::recording::editor::webcam::LayoutCue {
                at,
                layout,
                position: None,
                cutout_x: None,
            });
            layouts
                .cues
                .sort_by(|left, right| left.at.total_cmp(&right.at));
            selected_set.set(
                layouts
                    .cues
                    .iter()
                    .position(|cue| (cue.at - at).abs() < 1e-6),
            );
        });
        self.state.lock().unwrap().webcam_selected_cue = selected.get();
        (self.on_change)();
    }

    pub(super) fn delete_cue_at(&self, index: usize) {
        (self.pause)();
        self.update_layouts(&|layouts| {
            if index < layouts.cues.len() {
                layouts.cues.remove(index);
            }
        });
        let mut guard = self.state.lock().unwrap();
        if guard.webcam_selected_cue == Some(index) {
            guard.webcam_selected_cue = None;
        } else if let Some(selected) = guard.webcam_selected_cue {
            if selected != WEBCAM_CAMERA_SELECTION && selected > index {
                guard.webcam_selected_cue = Some(selected - 1);
            }
        }
        drop(guard);
        (self.on_change)();
    }
}

fn camera_thumbnail_path(path: &Path) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(metadata) = std::fs::metadata(path) {
        metadata.len().hash(&mut hasher);
        if let Ok(modified) = metadata.modified() {
            if let Ok(elapsed) = modified.duration_since(UNIX_EPOCH) {
                elapsed.as_secs().hash(&mut hasher);
            }
        }
    }
    let output = std::env::temp_dir().join(format!(
        "apexshot-camera-thumb-{:016x}.png",
        hasher.finish()
    ));
    if output
        .metadata()
        .map(|metadata| metadata.len() > 0)
        .unwrap_or(false)
    {
        return Some(output);
    }
    let status = crate::recording::editor::ffmpeg::ffmpeg_command()
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-ss", "0", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=240:150:force_original_aspect_ratio=increase,crop=240:150",
            "-f",
            "image2",
            "-update",
            "1",
        ])
        .arg(&output)
        .status()
        .ok()?;
    (status.success() && output.is_file()).then_some(output)
}

fn load_camera_thumbnail(
    path: PathBuf,
    picture: Picture,
    placeholder: DrawingArea,
    current: Rc<RefCell<Option<PathBuf>>>,
    cache: Rc<RefCell<Option<(PathBuf, gdk::Texture)>>>,
) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = camera_thumbnail_path(&path);
        let _ = sender.send((path, result));
    });
    glib::timeout_add_local(Duration::from_millis(40), move || {
        match receiver.try_recv() {
            Ok((path, Some(file))) => {
                if current.borrow().as_ref() != Some(&path) {
                    return glib::ControlFlow::Break;
                }
                if let Ok(pixbuf) = Pixbuf::from_file(&file) {
                    let texture = gdk::Texture::for_pixbuf(&pixbuf);
                    picture.set_paintable(Some(&texture));
                    placeholder.set_visible(false);
                    *cache.borrow_mut() = Some((path, texture));
                }
                glib::ControlFlow::Break
            }
            Ok((_, None)) | Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        }
    });
}

struct ClipCard {
    root: GtkBox,
    refresh: Rc<dyn Fn()>,
}

fn build_clip_card(bindings: &WebcamBindings) -> ClipCard {
    let root = GtkBox::new(Orientation::Vertical, 8);
    root.set_hexpand(true);

    let empty = Button::with_label(&t("Import camera clip…"));
    empty.set_has_frame(false);
    empty.add_css_class("recording-editor-camera-clip-action");
    empty.set_hexpand(true);
    empty.set_tooltip_text(Some(&t(
        "Use a video file as the camera layer over this recording.",
    )));
    empty.connect_clicked({
        let bindings = bindings.clone();
        move |button| bindings.choose_clip(button)
    });

    let card = GtkBox::new(Orientation::Vertical, 8);
    card.add_css_class("recording-editor-camera-clip-card");
    card.set_hexpand(true);
    let top = GtkBox::new(Orientation::Horizontal, 10);
    top.set_hexpand(true);
    let overlay = Overlay::new();
    overlay.add_css_class("recording-editor-camera-thumb");
    overlay.set_size_request(ui_px_i(84), ui_px_i(54));
    overlay.set_valign(Align::Center);
    let picture = Picture::new();
    picture.set_content_fit(ContentFit::Cover);
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    let placeholder = Glyph::Webcam.widget();
    placeholder.set_halign(Align::Center);
    placeholder.set_valign(Align::Center);
    placeholder.set_opacity(0.45);
    overlay.set_child(Some(&picture));
    overlay.add_overlay(&placeholder);
    let info = GtkBox::new(Orientation::Vertical, 3);
    info.set_hexpand(true);
    info.set_valign(Align::Center);
    let name = Label::new(None);
    name.add_css_class("recording-editor-camera-clip-name");
    name.set_xalign(0.0);
    name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    name.set_max_width_chars(14);
    let duration = Label::new(None);
    duration.add_css_class("recording-editor-zoom-hint");
    duration.set_xalign(0.0);
    info.append(&name);
    info.append(&duration);
    top.append(&overlay);
    top.append(&info);
    card.append(&top);

    let actions = GtkBox::new(Orientation::Vertical, 6);
    let replace = Button::with_label(&t("Replace camera clip…"));
    replace.set_has_frame(false);
    replace.add_css_class("recording-editor-camera-clip-action");
    replace.set_hexpand(true);
    replace.connect_clicked({
        let bindings = bindings.clone();
        move |button| bindings.choose_clip(button)
    });
    let remove = Button::with_label(&t("Remove camera clip"));
    remove.set_has_frame(false);
    remove.add_css_class("recording-editor-camera-clip-action");
    remove.set_hexpand(true);
    remove.connect_clicked({
        let bindings = bindings.clone();
        move |button| bindings.confirm_remove_clip(button)
    });
    actions.append(&replace);
    actions.append(&remove);
    card.append(&actions);
    root.append(&empty);
    root.append(&card);

    let current = Rc::new(RefCell::new(None::<PathBuf>));
    let requested = Rc::new(RefCell::new(None::<PathBuf>));
    let cache = Rc::new(RefCell::new(None::<(PathBuf, gdk::Texture)>));
    let refresh = {
        let state = bindings.state.clone();
        let webcam = bindings.webcam.clone();
        let empty = empty.clone();
        let card = card.clone();
        let picture = picture.clone();
        let placeholder = placeholder.clone();
        let name = name.clone();
        let duration = duration.clone();
        let current = current.clone();
        let requested = requested.clone();
        let cache = cache.clone();
        Rc::new(move || {
            let has_track = webcam.has_track();
            let path = if has_track {
                state
                    .lock()
                    .unwrap()
                    .webcam_clip
                    .clone()
                    .or_else(|| webcam.track_path())
            } else {
                None
            };
            empty.set_visible(path.is_none());
            card.set_visible(path.is_some());
            if *current.borrow() != path {
                *current.borrow_mut() = path.clone();
                placeholder.set_visible(true);
                picture.set_paintable(None::<&gdk::Texture>);
            }
            if let Some(path) = path {
                name.set_text(
                    &path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
                duration.set_text(
                    &webcam
                        .clip_duration()
                        .map(format_clip_length)
                        .unwrap_or_default(),
                );
                let cached = cache
                    .borrow()
                    .as_ref()
                    .filter(|(cached_path, _)| *cached_path == path)
                    .map(|(_, texture)| texture.clone());
                if let Some(texture) = cached {
                    picture.set_paintable(Some(&texture));
                    placeholder.set_visible(false);
                } else if *requested.borrow() != Some(path.clone()) {
                    *requested.borrow_mut() = Some(path.clone());
                    *cache.borrow_mut() = None;
                    load_camera_thumbnail(
                        path,
                        picture.clone(),
                        placeholder.clone(),
                        current.clone(),
                        cache.clone(),
                    );
                }
            }
        }) as Rc<dyn Fn()>
    };
    ClipCard { root, refresh }
}

struct CameraControls {
    enabled_row: GtkBox,
    mirror_row: GtkBox,
    delay: FillSlider,
    silence_row: GtkBox,
    silence_seconds: FillSlider,
    refresh: Rc<dyn Fn(crate::recording::editor::webcam::LayerSettings)>,
}

fn toggle_row(label_text: &str, toggle: &CheckButton) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.add_css_class("recording-editor-zoom-classic");
    row.set_hexpand(true);
    let label = Label::new(Some(label_text));
    label.add_css_class("recording-editor-zoom-classic-label");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_valign(Align::Center);
    row.append(&label);
    row.append(toggle);
    row
}

fn build_camera_controls(bindings: &WebcamBindings) -> CameraControls {
    use crate::recording::editor::webcam::{
        LayerSettings, MAX_CAMERA_DELAY_SECONDS, MAX_SILENCE_SECONDS, MIN_SILENCE_SECONDS,
    };

    let enabled = sidebar_toggle(&t("Show camera"));
    let enabled_row = toggle_row(&t("Show camera"), &enabled);
    let mirror = sidebar_toggle(&t("Mirror camera"));
    let mirror_row = toggle_row(&t("Mirror camera"), &mirror);
    let silence = sidebar_toggle(&t("Hide during silence"));
    let silence_row = toggle_row(&t("Hide during silence"), &silence);

    let syncing = Rc::new(Cell::new(false));
    let delay = FillSlider::new_with_value_text(&t("Camera delay"), |value, _, _| {
        format!("{value:+.2}s")
    });
    delay.set_range(-MAX_CAMERA_DELAY_SECONDS, MAX_CAMERA_DELAY_SECONDS);
    delay.set_increments(0.01, 0.05);
    delay.connect_value_changed({
        let bindings = bindings.clone();
        let syncing = syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            bindings.update_settings(&|settings| settings.delay_seconds = value);
            (bindings.on_change)();
        }
    });
    let silence_seconds = FillSlider::new_with_value_text(&t("Silence length"), |value, _, _| {
        format!("{value:.1}s")
    });
    silence_seconds.set_range(MIN_SILENCE_SECONDS, MAX_SILENCE_SECONDS);
    silence_seconds.set_increments(0.5, 1.0);
    silence_seconds.connect_value_changed({
        let bindings = bindings.clone();
        let syncing = syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            bindings.update_settings(&|settings| {
                if settings.hide_during_silence.is_some() {
                    settings.hide_during_silence = Some(value);
                }
            });
            (bindings.on_change)();
        }
    });
    bind_switch(
        &enabled,
        syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| {
                bindings.update_settings(&|settings| settings.enabled = active);
                (bindings.on_change)();
            }
        },
    );
    bind_switch(
        &mirror,
        syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| {
                bindings.update_settings(&|settings| settings.mirror = active);
                (bindings.on_change)();
            }
        },
    );
    bind_switch(
        &silence,
        syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| {
                bindings.update_settings(&|settings| {
                    settings.hide_during_silence = active.then_some(5.0);
                });
                (bindings.on_change)();
            }
        },
    );

    let refresh = {
        let enabled = enabled.clone();
        let mirror = mirror.clone();
        let delay = delay.clone();
        let silence = silence.clone();
        let silence_seconds = silence_seconds.clone();
        let syncing = syncing.clone();
        Rc::new(move |settings: LayerSettings| {
            syncing.set(true);
            sync_switch(&enabled, settings.enabled);
            sync_switch(&mirror, settings.mirror);
            delay.set_value(settings.delay_seconds);
            sync_switch(&silence, settings.hide_during_silence.is_some());
            silence_seconds.set_value(settings.hide_during_silence.unwrap_or(5.0));
            silence_seconds.set_sensitive(settings.hide_during_silence.is_some());
            syncing.set(false);
        }) as Rc<dyn Fn(LayerSettings)>
    };

    CameraControls {
        enabled_row,
        mirror_row,
        delay,
        silence_row,
        silence_seconds,
        refresh,
    }
}

fn append_camera_controls(body: &GtkBox, controls: &CameraControls, include_show: bool) {
    if include_show {
        body.append(&controls.enabled_row);
    }
    body.append(&controls.mirror_row);
    body.append(&controls.delay.widget());
    body.append(&controls.silence_row);
    body.append(&controls.silence_seconds.widget());
}

fn build_webcam_panel(
    state: Arc<Mutex<VideoEditState>>,
    webcam: Rc<crate::recording::editor::webcam::WebcamModel>,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
) -> ClipsPage {
    let bindings = WebcamBindings::new(state.clone(), webcam.clone(), on_change.clone(), pause_playback);

    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);
    let body = GtkBox::new(Orientation::Vertical, 10);
    body.add_css_class("recording-editor-zoom-body");
    body.set_hexpand(true);

    let card = build_clip_card(&bindings);
    let no_camera = Label::new(Some(&t(
        "This recording has no camera layer. Import a camera clip to add one.",
    )));
    no_camera.add_css_class("recording-editor-zoom-hint");
    no_camera.set_wrap(true);
    no_camera.set_xalign(0.0);
    no_camera.set_max_width_chars(26);
    let camera_error = Label::new(None);
    camera_error.add_css_class("recording-editor-zoom-hint");
    camera_error.set_wrap(true);
    camera_error.set_xalign(0.0);
    camera_error.set_visible(false);

    let controls = build_camera_controls(&bindings);
    let controls_box = GtkBox::new(Orientation::Vertical, 8);
    controls_box.set_hexpand(true);
    append_camera_controls(&controls_box, &controls, true);

    let changes_section = sidebar_section(&t("Changes"));
    let changes_hint = Label::new(Some(&t(
        "Select a change on the timeline or in Layers to edit it in the right sidebar.",
    )));
    changes_hint.add_css_class("recording-editor-zoom-hint");
    changes_hint.set_wrap(true);
    changes_hint.set_xalign(0.0);
    changes_hint.set_max_width_chars(26);
    let changes_list = GtkBox::new(Orientation::Vertical, 4);
    changes_list.set_hexpand(true);
    changes_section.body.append(&changes_hint);
    changes_section.body.append(&changes_list);

    body.append(&no_camera);
    body.append(&card.root);
    body.append(&camera_error);
    body.append(&controls_box);
    body.append(&changes_section.root);

    let refresh = {
        let state = state.clone();
        let webcam = webcam.clone();
        let bindings = bindings.clone();
        let card = card.refresh.clone();
        let controls = controls.refresh.clone();
        let no_camera = no_camera.clone();
        let camera_error = camera_error.clone();
        let controls_box = controls_box.clone();
        let changes_section = changes_section.root.clone();
        let changes_list = changes_list.clone();
        Rc::new(move || {
            let has_track = webcam.has_track();
            no_camera.set_visible(!has_track);
            controls_box.set_visible(has_track);
            changes_section.set_visible(has_track);
            let error = webcam.error();
            camera_error.set_visible(error.is_some());
            camera_error.set_text(error.as_deref().unwrap_or(""));
            (card)();
            (controls)(webcam.settings().unwrap_or_default());

            while let Some(child) = changes_list.first_child() {
                changes_list.remove(&child);
            }
            let layouts = webcam.layouts().clamped();
            let selected = state.lock().unwrap().webcam_selected_cue;
            for (index, cue) in layouts.cues.iter().enumerate() {
                let row = Button::new();
                row.set_has_frame(false);
                row.add_css_class("recording-editor-webcam-change-row");
                if selected == Some(index) {
                    row.add_css_class("recording-editor-webcam-change-selected");
                }
                let content = GtkBox::new(Orientation::Horizontal, 8);
                content.set_hexpand(true);
                let icon = Glyph::Webcam.widget();
                icon.set_opacity(0.68);
                content.append(&icon);
                let label = Label::new(Some(&webcam_layout_name(cue.layout)));
                label.set_hexpand(true);
                label.set_xalign(0.0);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                content.append(&label);
                let when = Label::new(Some(&format_clip_length(cue.at)));
                when.add_css_class("video-layer-detail");
                content.append(&when);
                row.set_child(Some(&content));
                row.connect_clicked({
                    let bindings = bindings.clone();
                    move |_| bindings.select_cue(index)
                });
                changes_list.append(&row);
            }
        }) as Rc<dyn Fn()>
    };
    refresh();

    let scroll = sidebar_scroll(&body);
    scroll.set_propagate_natural_width(false);
    panel.append(&scroll);
    ClipsPage {
        widget: panel,
        refresh,
    }
}

fn build_camera_scope_page(bindings: WebcamBindings) -> ClipsPage {
    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.add_css_class("video-clip-controls");
    body.set_hexpand(true);

    let card = build_clip_card(&bindings);
    let controls = build_camera_controls(&bindings);
    body.append(&card.root);
    append_camera_controls(&body, &controls, true);

    let refresh = {
        let card = card.refresh.clone();
        let controls = controls.refresh.clone();
        let webcam = bindings.webcam.clone();
        Rc::new(move || {
            (card)();
            (controls)(webcam.settings().unwrap_or_default());
        }) as Rc<dyn Fn()>
    };
    refresh();
    ClipsPage {
        widget: body,
        refresh,
    }
}

fn layout_option(layout: crate::recording::editor::webcam::CameraLayout) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("recording-editor-webcam-layout-option");
    button.set_has_frame(false);
    button.set_hexpand(true);
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_hexpand(true);
    row.set_margin_start(ui_px_i(2));
    row.set_margin_end(ui_px_i(2));
    let icon = Glyph::Webcam.widget();
    icon.set_opacity(0.72);
    row.append(&icon);
    let label = Label::new(Some(&webcam_layout_name(layout)));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&label);
    let tick = Label::new(Some("✓"));
    tick.add_css_class("recording-editor-webcam-layout-tick");
    row.append(&tick);
    button.set_child(Some(&row));
    button
}

fn build_webcam_scope_page(bindings: WebcamBindings) -> ClipsPage {
    use crate::recording::editor::webcam::{
        CameraLayout, LayoutSettings, MAX_CUTOUT_INSET, MAX_CUTOUT_SIZE, MAX_SIZE, MAX_SPLIT_RATIO,
        MIN_CUTOUT_SIZE, MIN_SIZE, MIN_SPLIT_RATIO,
    };

    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.add_css_class("video-clip-controls");
    body.set_hexpand(true);

    let (summary, count, when) = clip_summary("");
    body.append(&summary);

    let options = GtkBox::new(Orientation::Vertical, 4);
    options.add_css_class("recording-editor-webcam-layout-options");
    options.set_hexpand(true);
    let mut layout_buttons: Vec<(CameraLayout, ToggleButton)> = Vec::new();
    let mut first_layout: Option<ToggleButton> = None;
    for (layout, tooltip) in WEBCAM_LAYOUTS {
        let button = layout_option(layout);
        button.set_tooltip_text(Some(&t(tooltip)));
        if let Some(first) = &first_layout {
            button.set_group(Some(first));
        } else {
            first_layout = Some(button.clone());
        }
        button.connect_toggled({
            let bindings = bindings.clone();
            move |button| {
                if !button.is_active() {
                    return;
                }
                (bindings.pause)();
                let selected = bindings.state.lock().unwrap().webcam_selected_cue;
                bindings.update_layouts(&|layouts| {
                    if let Some(cue) = selected.and_then(|index| layouts.cues.get_mut(index)) {
                        cue.layout = layout;
                    } else {
                        layouts.default_layout = layout;
                    }
                });
            }
        });
        options.append(&button);
        layout_buttons.push((layout, button));
    }
    body.append(&options);

    let layout_syncing = Rc::new(Cell::new(false));
    let transition_slider = FillSlider::new(&t("Transition"));
    transition_slider.set_range(0.0, 3.0);
    transition_slider.set_increments(0.05, 0.25);
    transition_slider.connect_value_changed({
        let bindings = bindings.clone();
        let syncing = layout_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            bindings.update_layouts(&|layouts| layouts.transition_seconds = value);
        }
    });
    body.append(&transition_slider.widget());

    let settings_sync = Rc::new(Cell::new(false));
    let bubble_section = sidebar_section(&t("Bubble"));
    let position_x =
        FillSlider::new_with_value_text(&t("Horizontal position"), |value, _, _| {
            format!("{:.0}%", value * 100.0)
        });
    position_x.set_range(0.0, 1.0);
    position_x.set_increments(0.01, 0.1);
    let position_y = FillSlider::new_with_value_text(&t("Vertical position"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    position_y.set_range(0.0, 1.0);
    position_y.set_increments(0.01, 0.1);
    let size_w = FillSlider::new_with_value_text(&t("Width"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    size_w.set_range(MIN_SIZE, MAX_SIZE);
    size_w.set_increments(0.01, 0.1);
    let size_h = FillSlider::new_with_value_text(&t("Height"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    size_h.set_range(MIN_SIZE, MAX_SIZE);
    size_h.set_increments(0.01, 0.1);
    let radius = FillSlider::new_with_value_text(&t("Corner radius"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    radius.set_range(0.0, 1.0);
    radius.set_increments(0.01, 0.1);
    let zoomed_scale = FillSlider::new_with_value_text(&t("Size while zoomed"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    zoomed_scale.set_range(0.25, 1.0);
    zoomed_scale.set_increments(0.01, 0.1);
    for (slider, change) in [
        (
            &position_x,
            (|settings: &mut crate::recording::editor::webcam::LayerSettings, value: f64| {
                settings.x = value
            }) as fn(&mut crate::recording::editor::webcam::LayerSettings, f64),
        ),
        (&position_y, |settings, value| settings.y = value),
        (&size_w, |settings, value| settings.w = value),
        (&size_h, |settings, value| settings.h = value),
        (&radius, |settings, value| settings.radius = value),
        (&zoomed_scale, |settings, value| settings.zoomed_scale = value),
    ] {
        slider.connect_value_changed({
            let bindings = bindings.clone();
            let syncing = settings_sync.clone();
            move |slider| {
                if syncing.get() {
                    return;
                }
                let value = slider.value();
                bindings.update_settings(&|settings| change(settings, value));
                (bindings.on_change)();
            }
        });
        bubble_section.body.append(&slider.widget());
    }
    body.append(&bubble_section.root);

    let split_section = sidebar_section(&t("Split"));
    let split_ratio = FillSlider::new_with_value_text(&t("Screen share"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    split_ratio.set_range(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
    split_ratio.set_increments(0.01, 0.05);
    split_ratio.connect_value_changed({
        let bindings = bindings.clone();
        let syncing = layout_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            bindings.update_layouts(&|layouts| layouts.split_ratio = value);
        }
    });
    let split_auto = sidebar_toggle(&t("Automatic split"));
    let split_auto_row = toggle_row(&t("Automatic split"), &split_auto);
    let split_flip = sidebar_toggle(&t("Swap sides"));
    let split_flip_row = toggle_row(&t("Swap sides"), &split_flip);
    let split_padded = sidebar_toggle(&t("Padded panes"));
    let split_padded_row = toggle_row(&t("Padded panes"), &split_padded);
    bind_switch(
        &split_auto,
        layout_syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| bindings.update_layouts(&|layouts| layouts.split_auto = active)
        },
    );
    bind_switch(
        &split_flip,
        layout_syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| bindings.update_layouts(&|layouts| layouts.split_flip = active)
        },
    );
    bind_switch(
        &split_padded,
        layout_syncing.clone(),
        bindings.pause.clone(),
        bindings.on_change.clone(),
        {
            let bindings = bindings.clone();
            move |active| bindings.update_layouts(&|layouts| layouts.split_padded = active)
        },
    );
    split_section.body.append(&split_ratio.widget());
    split_section.body.append(&split_auto_row);
    split_section.body.append(&split_flip_row);
    split_section.body.append(&split_padded_row);
    body.append(&split_section.root);

    let cutout_section = sidebar_section(&t("Cutout"));
    let cutout_x = FillSlider::new_with_value_text(&t("Cutout position"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    cutout_x.set_range(0.0, 1.0);
    cutout_x.set_increments(0.01, 0.1);
    let cutout_size = FillSlider::new_with_value_text(&t("Cutout size"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    cutout_size.set_range(MIN_CUTOUT_SIZE, MAX_CUTOUT_SIZE);
    cutout_size.set_increments(0.01, 0.1);
    let cutout_softness = FillSlider::new_with_value_text(&t("Edge softness"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    cutout_softness.set_range(0.0, 1.0);
    cutout_softness.set_increments(0.01, 0.1);
    let cutout_inset = FillSlider::new_with_value_text(&t("Edge inset"), |value, _, _| {
        format!("{value:.1} px")
    });
    cutout_inset.set_range(0.0, MAX_CUTOUT_INSET);
    cutout_inset.set_increments(0.1, 1.0);
    for (slider, change) in [
        (
            &cutout_x,
            (|layouts: &mut LayoutSettings, value: f64| layouts.cutout_position_x = value)
                as fn(&mut LayoutSettings, f64),
        ),
        (&cutout_size, |layouts, value| layouts.cutout_size = value),
        (&cutout_softness, |layouts, value| layouts.cutout_softness = value),
        (&cutout_inset, |layouts, value| layouts.cutout_inset = value),
    ] {
        slider.connect_value_changed({
            let bindings = bindings.clone();
            let syncing = settings_sync.clone();
            move |slider| {
                if syncing.get() {
                    return;
                }
                let value = slider.value();
                bindings.update_layouts(&|layouts| change(layouts, value));
            }
        });
        cutout_section.body.append(&slider.widget());
    }
    body.append(&cutout_section.root);

    let style_hint = Label::new(Some(&t("No placement settings for this style.")));
    style_hint.add_css_class("recording-editor-zoom-hint");
    style_hint.set_xalign(0.0);
    style_hint.set_wrap(true);
    body.append(&style_hint);

    let cue_row = GtkBox::new(Orientation::Horizontal, 6);
    cue_row.set_hexpand(true);
    let add_cue = Button::with_label(&t("Add change"));
    add_cue.set_has_frame(false);
    add_cue.add_css_class("recording-editor-webcam-change-btn");
    add_cue.set_hexpand(true);
    add_cue.set_tooltip_text(Some(&t("Add a layout change at the playhead.")));
    add_cue.connect_clicked({
        let bindings = bindings.clone();
        move |_| bindings.add_cue()
    });
    let delete_cue = Button::with_label(&t("Delete change"));
    delete_cue.set_has_frame(false);
    delete_cue.add_css_class("recording-editor-webcam-change-btn");
    delete_cue.add_css_class("destructive");
    delete_cue.set_hexpand(true);
    delete_cue.set_tooltip_text(Some(&t("Delete this layout change.")));
    delete_cue.connect_clicked({
        let bindings = bindings.clone();
        move |_| {
            if let Some(index) = bindings
                .state
                .lock()
                .unwrap()
                .webcam_selected_cue
                .filter(|&index| index != WEBCAM_CAMERA_SELECTION)
            {
                bindings.delete_cue_at(index);
            }
        }
    });
    cue_row.append(&add_cue);
    cue_row.append(&delete_cue);
    body.append(&cue_row);

    let refresh = {
        let state = bindings.state.clone();
        let webcam = bindings.webcam.clone();
        let count = count.clone();
        let when = when.clone();
        let transition_slider = transition_slider.clone();
        let bubble_section = bubble_section.root.clone();
        let split_section = split_section.root.clone();
        let cutout_section = cutout_section.root.clone();
        let style_hint = style_hint.clone();
        let delete_cue = delete_cue.clone();
        let position_x = position_x.clone();
        let position_y = position_y.clone();
        let size_w = size_w.clone();
        let size_h = size_h.clone();
        let radius = radius.clone();
        let zoomed_scale = zoomed_scale.clone();
        let split_ratio = split_ratio.clone();
        let split_auto = split_auto.clone();
        let split_flip = split_flip.clone();
        let split_padded = split_padded.clone();
        let cutout_x = cutout_x.clone();
        let cutout_size = cutout_size.clone();
        let cutout_softness = cutout_softness.clone();
        let cutout_inset = cutout_inset.clone();
        let layout_syncing = layout_syncing.clone();
        let settings_sync = settings_sync.clone();
        Rc::new(move || {
            let has_track = webcam.has_track();
            let layouts = webcam.layouts().clamped();
            let settings = webcam.settings().unwrap_or_default();
            let selected = state.lock().unwrap().webcam_selected_cue;
            let selected_valid = selected
                .filter(|&index| index != WEBCAM_CAMERA_SELECTION)
                .filter(|&index| index < layouts.cues.len());
            let editing = selected_valid
                .and_then(|index| layouts.cues.get(index))
                .map(|cue| cue.layout)
                .unwrap_or(layouts.default_layout);
            if let Some(index) = selected_valid {
                let current = (index + 1).to_string();
                let total = layouts.cues.len().to_string();
                count.set_text(&tfmt(
                    "Change {current} of {total}",
                    &[("current", current.as_str()), ("total", total.as_str())],
                ));
                when.set_text(&format_clip_length(layouts.cues[index].at));
            } else {
                count.set_text(&t("Default layout"));
                when.set_text("");
            }
            layout_syncing.set(true);
            for (layout, button) in &layout_buttons {
                button.set_active(*layout == editing);
            }
            transition_slider.set_value(layouts.transition_seconds);
            transition_slider.set_sensitive(has_track && !layouts.cues.is_empty());
            delete_cue.set_visible(selected_valid.is_some());
            bubble_section.set_visible(editing == CameraLayout::CameraOverlay);
            split_section.set_visible(editing == CameraLayout::SplitScreen);
            cutout_section.set_visible(editing == CameraLayout::CameraCutout);
            style_hint.set_visible(matches!(
                editing,
                CameraLayout::FullscreenCamera | CameraLayout::ScreenOnly
            ));
            settings_sync.set(true);
            position_x.set_value(settings.x);
            position_y.set_value(settings.y);
            size_w.set_value(settings.w);
            size_h.set_value(settings.h);
            radius.set_value(settings.radius);
            zoomed_scale.set_value(settings.zoomed_scale);
            settings_sync.set(false);
            let frame_aspect = {
                let guard = state.lock().unwrap();
                f64::from(guard.metadata.width.max(1)) / f64::from(guard.metadata.height.max(1))
            };
            split_ratio.set_value(if layouts.split_auto {
                webcam.auto_split_share(frame_aspect)
            } else {
                layouts.split_ratio
            });
            split_ratio.set_sensitive(!layouts.split_auto);
            sync_switch(&split_auto, layouts.split_auto);
            sync_switch(&split_flip, layouts.split_flip);
            sync_switch(&split_padded, layouts.split_padded);
            settings_sync.set(true);
            cutout_x.set_value(layouts.cutout_position_x);
            cutout_size.set_value(layouts.cutout_size);
            cutout_softness.set_value(layouts.cutout_softness);
            cutout_inset.set_value(layouts.cutout_inset);
            settings_sync.set(false);
            layout_syncing.set(false);
        }) as Rc<dyn Fn()>
    };
    refresh();
    ClipsPage {
        widget: body,
        refresh,
    }
}

#[cfg(test)]
mod webcam_panel_tests {
    #[test]
    fn the_webcam_panel_keeps_the_clip_card_camera_controls_and_changes() {
        let source = include_str!("tool_sidebar_webcam.rs");
        for control in [
            "Import camera clip…",
            "Replace camera clip…",
            "Remove camera clip",
            "Show camera",
            "Mirror camera",
            "Hide during silence",
            "Camera delay",
            "Remove camera clip?",
            "Select a change on the timeline or in Layers",
            "panel.add_css_class(\"recording-editor-zoom-panel\")",
            "scroll.set_propagate_natural_width(false)",
        ] {
            assert!(source.contains(control), "the Webcam panel needs {control}");
        }
    }

    #[test]
    fn the_right_sidebar_webcam_panels_keep_per_style_settings() {
        let source = include_str!("tool_sidebar_webcam.rs");
        for control in [
            "fn build_camera_scope_page",
            "fn build_webcam_scope_page",
            "recording-editor-webcam-layout-option",
            "recording-editor-webcam-layout-tick",
            "Horizontal position",
            "Vertical position",
            "Size while zoomed",
            "Screen share",
            "Automatic split",
            "Swap sides",
            "Padded panes",
            "Cutout position",
            "Cutout size",
            "Edge softness",
            "Edge inset",
            "No placement settings for this style.",
            "Add change",
            "Delete change",
            "Change {current} of {total}",
        ] {
            assert!(source.contains(control), "the right sidebar Webcam panel needs {control}");
        }
    }

    #[test]
    fn replacing_a_camera_clip_keeps_layout_while_first_import_resets() {
        let source = include_str!("tool_sidebar_webcam.rs");
        assert!(source.contains("let replacing = self.webcam.has_track();"));
        assert!(source.contains("if !replacing {"));
        assert!(source.contains("if replacing && self.webcam.has_track() {"));
        assert!(source.contains("self.webcam.set_layouts(previous_layouts.clone());"));
        assert!(source.contains("self.webcam.set_settings(settings);"));
    }
}
