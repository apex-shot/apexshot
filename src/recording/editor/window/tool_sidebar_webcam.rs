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

type CameraPoster = Rc<RefCell<Option<(PathBuf, gtk4::cairo::ImageSurface)>>>;

#[derive(Clone)]
pub(super) struct WebcamBindings {
    poster: CameraPoster,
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
            poster: Rc::new(RefCell::new(None)),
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

    fn choose_clip(&self, anchor: &impl IsA<Widget>, layout: Option<CameraLayout>) {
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
                if bindings.webcam.has_track() {
                    if let Some(layout) = layout {
                        bindings.update_layouts(&|layouts| layouts.default_layout = layout);
                    }
                    bindings.select_camera();
                }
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
        if let Some(index) = selected.get() {
            self.select_cue(index);
        }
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
    poster: CameraPoster,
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
                    if let Ok(surface) = gtk4::cairo::ImageSurface::create(
                        gtk4::cairo::Format::ARgb32, pixbuf.width(), pixbuf.height(),
                    ) {
                        if let Ok(cr) = gtk4::cairo::Context::new(&surface) {
                            cr.set_source_pixbuf(&pixbuf, 0.0, 0.0);
                            let _ = cr.paint();
                            *poster.borrow_mut() = Some((path.clone(), surface));
                        }
                    }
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
    let root = GtkBox::new(Orientation::Horizontal, ui_px_i(8));
    root.set_hexpand(true);
    root.set_valign(Align::Start);
    root.add_css_class("recording-editor-camera-clip-card");
    let overlay = Overlay::new();
    overlay.add_css_class("recording-editor-camera-thumb");
    overlay.set_size_request(ui_px_i(56), ui_px_i(40));
    overlay.set_overflow(gtk4::Overflow::Hidden);
    overlay.set_valign(Align::Center);
    let picture = Picture::new();
    picture.set_content_fit(ContentFit::Cover);
    picture.set_can_shrink(true);
    let placeholder = Glyph::Webcam.widget();
    placeholder.set_halign(Align::Center);
    placeholder.set_valign(Align::Center);
    placeholder.set_opacity(0.45);
    overlay.add_overlay(&picture);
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
    root.append(&overlay);
    root.append(&info);
    let replace = Button::with_label(&t("Replace"));
    replace.set_tooltip_text(Some(&t("Replace camera clip…")));
    replace.set_has_frame(false);
    replace.add_css_class("recording-editor-camera-clip-action");
    replace.set_valign(Align::Center);
    replace.connect_clicked({
        let bindings = bindings.clone();
        move |button| bindings.choose_clip(button, None)
    });
    root.append(&replace);

    let current = Rc::new(RefCell::new(None::<PathBuf>));
    let requested = Rc::new(RefCell::new(None::<PathBuf>));
    let cache = Rc::new(RefCell::new(None::<(PathBuf, gdk::Texture)>));
    let refresh = {
        let state = bindings.state.clone();
        let webcam = bindings.webcam.clone();
        let root = root.clone();
        let picture = picture.clone();
        let placeholder = placeholder.clone();
        let name = name.clone();
        let duration = duration.clone();
        let current = current.clone();
        let requested = requested.clone();
        let cache = cache.clone();
        let poster = bindings.poster.clone();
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
            root.set_visible(path.is_some());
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
                        poster.clone(),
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
            silence_seconds.widget().set_visible(settings.hide_during_silence.is_some());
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
    body.append(&controls.silence_row);
    body.append(&controls.silence_seconds.widget());
    body.append(&controls.delay.widget());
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

    let source = Button::new();
    source.set_has_frame(false);
    source.add_css_class("recording-editor-camera-clip-action");
    source.connect_clicked({
        let bindings = bindings.clone();
        move |button| {
            if bindings.webcam.has_track() {
                bindings.select_camera();
            } else {
                bindings.choose_clip(button, None);
            }
        }
    });
    let camera_error = Label::new(None);
    camera_error.add_css_class("recording-editor-zoom-hint");
    camera_error.set_wrap(true);
    camera_error.set_xalign(0.0);
    camera_error.set_visible(false);

    let layouts = build_layout_gallery(bindings);
    body.append(&source);
    body.append(&camera_error);
    body.append(&layouts.widget);

    let refresh = {
        let webcam = webcam.clone();
        let camera_error = camera_error.clone();
        let previous = Cell::new(None);
        Rc::new(move || {
            let has_track = webcam.has_track();
            (layouts.refresh)();
            if previous.replace(Some(has_track)) != Some(has_track) {
                source.set_label(&t(if has_track { "Camera settings →" } else { "Import camera clip…" }));
            }
            let error = webcam.error();
            camera_error.set_visible(error.is_some());
            camera_error.set_text(error.as_deref().unwrap_or(""));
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
    body.set_valign(Align::Start);
    let placement = build_webcam_scope_page(bindings.clone());
    placement.widget.remove_css_class("recording-editor-zoom-body");
    body.append(&card.root);
    append_camera_controls(&body, &controls, true);
    body.append(&placement.widget);

    let refresh = {
        let card = card.refresh.clone();
        let controls = controls.refresh.clone();
        let webcam = bindings.webcam.clone();
        Rc::new(move || {
            (placement.refresh)();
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

#[path = "webcam_art.rs"]
mod webcam_art;

fn layout_option(layout: CameraLayout) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("recording-editor-webcam-layout-option");
    button.set_has_frame(false);
    button.set_hexpand(true);
    let name = webcam_layout_name(layout);
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    let column = GtkBox::new(Orientation::Vertical, ui_px_i(5));
    column.append(&webcam_art::thumbnail(layout));
    let caption = Label::new(Some(&name));
    caption.add_css_class("recording-editor-redaction-card-label");
    caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    column.append(&caption);
    button.set_child(Some(&column));
    button
}

fn build_layout_gallery(bindings: WebcamBindings) -> ClipsPage {
    let options = sidebar_section(&t("Layouts"));
    let top = GtkBox::new(Orientation::Horizontal, ui_px_i(6));
    let bottom = GtkBox::new(Orientation::Horizontal, ui_px_i(6));
    for row in [&top, &bottom] {
        row.set_homogeneous(true);
        options.body.append(row);
    }
    let layout_syncing = Rc::new(Cell::new(false));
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
            let syncing = layout_syncing.clone();
            move |button| {
                if syncing.get() || !button.is_active() {
                    return;
                }
                if !bindings.webcam.has_track() {
                    button.set_active(false);
                    bindings.choose_clip(button, Some(layout));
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
                if selected.is_none() {
                    bindings.select_camera();
                }
            }
        });
        if layout_buttons.len() < 3 {
            top.append(&button);
        } else {
            bottom.append(&button);
        }
        layout_buttons.push((layout, button));
    }
    let add = Button::with_label(&t("Add change"));
    add.set_has_frame(false);
    add.add_css_class("recording-editor-webcam-change-btn");
    add.set_tooltip_text(Some(&t("Add a layout change at the playhead.")));
    add.connect_clicked({
        let bindings = bindings.clone();
        move |_| bindings.add_cue()
    });
    options.body.append(&add);
    let refresh = Rc::new(move || {
        let has_track = bindings.webcam.has_track();
        let layouts = bindings.webcam.layouts();
        let (selected, at) = {
            let state = bindings.state.lock().unwrap();
            (state.webcam_selected_cue, state.playhead_seconds)
        };
        let editing = selected.and_then(|index| layouts.cues.get(index))
            .map_or(layouts.default_layout, |cue| cue.layout);
        layout_syncing.set(true);
        for (layout, button) in &layout_buttons {
            button.set_active(has_track && *layout == editing);
        }
        layout_syncing.set(false);
        add.set_visible(has_track);
        add.set_sensitive(!layouts.cues.iter().any(|cue| (cue.at - at).abs() < 0.05));
    });
    ClipsPage { widget: options.root, refresh }
}

#[path = "webcam_placement.rs"]
mod webcam_placement;

fn build_webcam_scope_page(bindings: WebcamBindings) -> ClipsPage {
    use crate::recording::editor::webcam::{
        CameraLayout, LayoutSettings, MAX_CUTOUT_INSET, MAX_CUTOUT_SIZE, MAX_SPLIT_RATIO,
        MIN_CUTOUT_SIZE, MIN_SPLIT_RATIO,
    };
    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.add_css_class("video-clip-controls");
    body.set_valign(Align::Start);
    body.set_hexpand(true);
    let (summary, count, when) = clip_summary("");
    body.append(&summary);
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
    let bubble = webcam_placement::build(&bindings);
    body.append(&bubble.widget);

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

    let refresh = {
        let state = bindings.state.clone();
        let webcam = bindings.webcam.clone();
        let count = count.clone();
        let when = when.clone();
        let transition_slider = transition_slider.clone();
        let bubble_section = bubble.widget.clone();
        let split_section = split_section.root.clone();
        let cutout_section = cutout_section.root.clone();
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
            transition_slider.set_value(layouts.transition_seconds);
            summary.set_visible(selected_valid.is_some());
            transition_slider.widget().set_visible(selected_valid.is_some());
            bubble_section.set_visible(has_track && editing == CameraLayout::CameraOverlay);
            split_section.set_visible(has_track && editing == CameraLayout::SplitScreen);
            cutout_section.set_visible(has_track && editing == CameraLayout::CameraCutout);
            if has_track && editing == CameraLayout::CameraOverlay {
                (bubble.refresh)();
            }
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
    fn the_webcam_panel_leaves_source_and_geometry_controls_to_the_inspector() {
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
            "panel.add_css_class(\"recording-editor-zoom-panel\")",
            "scroll.set_propagate_natural_width(false)",
        ] {
            assert!(source.contains(control), "the Webcam panel needs {control}");
        }
        let production = source.split("mod webcam_panel_tests").next().unwrap();
        let left = production.split("fn build_webcam_panel(").nth(1).unwrap().split("fn build_camera_scope_page").next().unwrap();
        assert!(left.contains("build_layout_gallery(bindings)"));
        assert!(!left.contains("build_camera_controls(") && !left.contains("build_clip_card("));
        assert!(!production.contains("changes_section"));
        assert!(!production.contains("Select a change on the timeline"));
    }

    #[test]
    fn the_right_sidebar_webcam_panels_keep_per_style_settings() {
        let source = include_str!("tool_sidebar_webcam.rs");
        for control in [
            "fn build_camera_scope_page",
            "fn build_webcam_scope_page",
            "recording-editor-webcam-layout-option",
            "webcam_art::thumbnail(layout)",
            "webcam_placement::build(&bindings)",
            "Screen share",
            "Automatic split",
            "Swap sides",
            "Padded panes",
            "Cutout position",
            "Cutout size",
            "Edge softness",
            "Edge inset",
            "Add change",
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
