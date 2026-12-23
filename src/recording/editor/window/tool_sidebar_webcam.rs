const WEBCAM_LAYOUTS: [(crate::recording::editor::webcam::CameraLayout, &str, &str); 5] = [
    (
        crate::recording::editor::webcam::CameraLayout::CameraOverlay,
        "Bubble",
        "Camera bubble on the screen.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::SplitScreen,
        "Split",
        "Put the screen and camera side by side.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::CameraCutout,
        "Cutout",
        "Set the camera person on the screen.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::FullscreenCamera,
        "Camera",
        "Fill the frame with the camera.",
    ),
    (
        crate::recording::editor::webcam::CameraLayout::ScreenOnly,
        "Screen",
        "Show the screen on its own.",
    ),
];

fn build_webcam_panel(
    state: Arc<Mutex<VideoEditState>>,
    webcam: Rc<crate::recording::editor::webcam::WebcamModel>,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
) -> ClipsPage {
    use crate::recording::editor::webcam::{
        CameraLayout, LayerSettings, LayoutCue, LayoutSettings, MAX_CUTOUT_INSET, MAX_CUTOUT_SIZE,
        MAX_CAMERA_DELAY_SECONDS, MAX_SIZE, MAX_SILENCE_SECONDS, MIN_CUTOUT_SIZE, MIN_SIZE, MIN_SILENCE_SECONDS,
        MIN_SPLIT_RATIO, MAX_SPLIT_RATIO,
    };

    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);
    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.set_hexpand(true);
    let syncing = Rc::new(Cell::new(false));

    let camera_section = sidebar_section(&t("Camera"), true);
    let import = Button::with_label(&t("Import camera clip…"));
    import.add_css_class("recording-editor-bg-none-row");
    import.add_css_class("recording-editor-zoom-reset-button");
    import.set_has_frame(false);
    import.set_hexpand(true);
    import.set_tooltip_text(Some(&t(
        "Use a video file as the camera layer over this recording.",
    )));
    let remove_clip = Button::with_label(&t("Remove camera clip"));
    remove_clip.add_css_class("recording-editor-bg-none-row");
    remove_clip.add_css_class("recording-editor-zoom-reset-button");
    remove_clip.set_has_frame(false);
    remove_clip.set_hexpand(true);
    let clip_name = Label::new(None);
    clip_name.add_css_class("recording-editor-zoom-hint");
    clip_name.set_xalign(0.0);
    clip_name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    clip_name.set_max_width_chars(22);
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

    let enabled_row = GtkBox::new(Orientation::Horizontal, 8);
    enabled_row.set_hexpand(true);
    let enabled_label = Label::new(Some(&t("Show camera")));
    enabled_label.add_css_class("recording-editor-zoom-classic-label");
    enabled_label.set_xalign(0.0);
    enabled_label.set_hexpand(true);
    let enabled = sidebar_toggle(&t("Show camera"));
    enabled_row.append(&enabled_label);
    enabled_row.append(&enabled);

    body.append(&import);
    body.append(&no_camera);
    body.append(&camera_error);
    camera_section.body.append(&clip_name);
    camera_section.body.append(&remove_clip);
    camera_section.body.append(&enabled_row);
    body.append(&camera_section.root);

    let update_settings = {
        let state = state.clone();
        let webcam = webcam.clone();
        let on_change = on_change.clone();
        Rc::new(move |change: &dyn Fn(&mut LayerSettings)| {
            let mut settings = webcam.settings().unwrap_or_default();
            change(&mut settings);
            let settings = settings.clamped();
            webcam.set_settings(settings);
            let mut guard = state.lock().unwrap();
            guard.webcam_settings = Some(settings);
            guard.webcam_layouts = Some(webcam.layouts());
            drop(guard);
            on_change();
        }) as Rc<dyn Fn(&dyn Fn(&mut LayerSettings))>
    };
    let update_layouts = {
        let state = state.clone();
        let webcam = webcam.clone();
        let on_change = on_change.clone();
        Rc::new(move |change: &dyn Fn(&mut LayoutSettings)| {
            let mut layouts = webcam.layouts();
            change(&mut layouts);
            let layouts = layouts.clamped();
            webcam.set_layouts(layouts.clone());
            let mut guard = state.lock().unwrap();
            guard.webcam_layouts = Some(layouts);
            if let Some(settings) = webcam.settings() {
                guard.webcam_settings = Some(settings);
            }
            drop(guard);
            on_change();
        }) as Rc<dyn Fn(&dyn Fn(&mut LayoutSettings))>
    };

    bind_switch(
        &enabled,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_settings = update_settings.clone();
            move |active| update_settings(&|settings| settings.enabled = active)
        },
    );

    let layout_section = sidebar_section(&t("Layout"), true);
    let layout_status = Label::new(None);
    layout_status.add_css_class("recording-editor-zoom-hint");
    layout_status.set_xalign(0.0);
    layout_section.body.append(&layout_status);

    let layout_grid = Grid::new();
    layout_grid.set_column_spacing(4);
    layout_grid.set_row_spacing(4);
    layout_grid.set_column_homogeneous(true);
    layout_grid.set_hexpand(true);
    let mut layout_buttons: Vec<(CameraLayout, ToggleButton)> = Vec::new();
    let mut first_layout: Option<ToggleButton> = None;
    for (index, (layout, label, tooltip)) in WEBCAM_LAYOUTS.into_iter().enumerate() {
        let button = ToggleButton::new();
        button.add_css_class("recording-editor-zoom-transition-btn");
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.set_tooltip_text(Some(&t(tooltip)));
        let layout_label = Label::new(Some(&t(label)));
        layout_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        button.set_child(Some(&layout_label));
        if let Some(first) = &first_layout {
            button.set_group(Some(first));
        } else {
            first_layout = Some(button.clone());
        }
        button.connect_toggled({
            let syncing = syncing.clone();
            let state = state.clone();
            let update_layouts = update_layouts.clone();
            let pause_playback = pause_playback.clone();
            move |button| {
                if syncing.get() || !button.is_active() {
                    return;
                }
                pause_playback();
                let selected = state.lock().unwrap().webcam_selected_cue;
                update_layouts(&|layouts| {
                    if let Some(cue) = selected.and_then(|index| layouts.cues.get_mut(index)) {
                        cue.layout = layout;
                    } else {
                        layouts.default_layout = layout;
                    }
                });
            }
        });
        layout_grid.attach(&button, (index % 2) as i32, (index / 2) as i32, 1, 1);
        layout_buttons.push((layout, button));
    }
    layout_section.body.append(&layout_grid);

    let cue_row = GtkBox::new(Orientation::Horizontal, 6);
    cue_row.set_hexpand(true);
    let add_cue = Button::with_label(&t("Add change"));
    add_cue.set_has_frame(false);
    add_cue.add_css_class("recording-editor-bg-none-row");
    add_cue.set_hexpand(true);
    add_cue.set_tooltip_text(Some(&t("Add a layout change at the playhead.")));
    let delete_cue = Button::with_label(&t("Delete change"));
    delete_cue.set_has_frame(false);
    delete_cue.add_css_class("recording-editor-bg-none-row");
    delete_cue.set_hexpand(true);
    delete_cue.set_tooltip_text(Some(&t("Delete this layout change.")));
    cue_row.append(&add_cue);
    cue_row.append(&delete_cue);
    layout_section.body.append(&cue_row);
    add_cue.connect_clicked({
        let state = state.clone();
        let webcam = webcam.clone();
        let update_layouts = update_layouts.clone();
        let pause_playback = pause_playback.clone();
        let on_change = on_change.clone();
        move |_| {
            pause_playback();
            let at = state.lock().unwrap().playhead_seconds.max(0.0);
            let layouts = webcam.layouts();
            if layouts.cues.iter().any(|cue| (cue.at - at).abs() < 0.05) {
                return;
            }
            let layout = layouts.default_layout;
            let selected = Rc::new(Cell::new(None));
            let selected_set = selected.clone();
            update_layouts(&|layouts| {
                layouts.cues.push(LayoutCue {
                    at,
                    layout,
                    position: None,
                    cutout_x: None,
                });
                layouts
                    .cues
                    .sort_by(|left, right| left.at.total_cmp(&right.at));
                selected_set.set(layouts.cues.iter().position(|cue| (cue.at - at).abs() < 1e-6));
            });
            state.lock().unwrap().webcam_selected_cue = selected.get();
            on_change();
        }
    });
    delete_cue.connect_clicked({
        let state = state.clone();
        let update_layouts = update_layouts.clone();
        let pause_playback = pause_playback.clone();
        let on_change = on_change.clone();
        move |_| {
            pause_playback();
            let Some(index) = state.lock().unwrap().webcam_selected_cue else {
                return;
            };
            update_layouts(&|layouts| {
                if index < layouts.cues.len() {
                    layouts.cues.remove(index);
                }
            });
            state.lock().unwrap().webcam_selected_cue = None;
            on_change();
        }
    });
    let transition_slider = FillSlider::new(&t("Transition"));
    transition_slider.set_range(0.0, 3.0);
    transition_slider.set_increments(0.05, 0.25);
    transition_slider.connect_value_changed({
        let syncing = syncing.clone();
        let update_layouts = update_layouts.clone();
        let pause_playback = pause_playback.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            pause_playback();
            let value = slider.value();
            update_layouts(&|layouts| layouts.transition_seconds = value);
        }
    });
    layout_section.body.append(&transition_slider.widget());
    body.append(&layout_section.root);

    let placement_section = sidebar_section(&t("Placement"), false);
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
    let delay = FillSlider::new_with_value_text(&t("Camera delay"), |value, _, _| {
        format!("{value:+.2}s")
    });
    delay.set_range(-MAX_CAMERA_DELAY_SECONDS, MAX_CAMERA_DELAY_SECONDS);
    delay.set_increments(0.01, 0.05);
    let mirror_row = GtkBox::new(Orientation::Horizontal, 8);
    mirror_row.set_hexpand(true);
    let mirror_label = Label::new(Some(&t("Mirror camera")));
    mirror_label.add_css_class("recording-editor-zoom-classic-label");
    mirror_label.set_xalign(0.0);
    mirror_label.set_hexpand(true);
    let mirror = sidebar_toggle(&t("Mirror camera"));
    mirror_row.append(&mirror_label);
    mirror_row.append(&mirror);
    bind_switch(
        &mirror,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_settings = update_settings.clone();
            move |active| update_settings(&|settings| settings.mirror = active)
        },
    );
    let silence_row = GtkBox::new(Orientation::Horizontal, 8);
    silence_row.set_hexpand(true);
    let silence_label = Label::new(Some(&t("Hide during silence")));
    silence_label.add_css_class("recording-editor-zoom-classic-label");
    silence_label.set_xalign(0.0);
    silence_label.set_hexpand(true);
    let silence = sidebar_toggle(&t("Hide during silence"));
    silence_row.append(&silence_label);
    silence_row.append(&silence);
    let silence_seconds = FillSlider::new_with_value_text(&t("Silence length"), |value, _, _| {
        format!("{value:.1}s")
    });
    silence_seconds.set_range(MIN_SILENCE_SECONDS, MAX_SILENCE_SECONDS);
    silence_seconds.set_increments(0.5, 1.0);
    for (slider, change) in [
        (
            &position_x,
            (|settings: &mut LayerSettings, value: f64| settings.x = value) as fn(&mut LayerSettings, f64),
        ),
        (&position_y, |settings, value| settings.y = value),
        (&size_w, |settings, value| settings.w = value),
        (&size_h, |settings, value| settings.h = value),
        (&radius, |settings, value| settings.radius = value),
        (&zoomed_scale, |settings, value| settings.zoomed_scale = value),
        (&delay, |settings, value| settings.delay_seconds = value),
    ] {
        slider.connect_value_changed({
            let syncing = syncing.clone();
            let update_settings = update_settings.clone();
            let pause_playback = pause_playback.clone();
            move |slider| {
                if syncing.get() {
                    return;
                }
                pause_playback();
                let value = slider.value();
                update_settings(&|settings| change(settings, value));
            }
        });
    }
    bind_switch(
        &silence,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_settings = update_settings.clone();
            move |active| {
                update_settings(&|settings| {
                    settings.hide_during_silence = active.then_some(5.0);
                });
            }
        },
    );
    silence_seconds.connect_value_changed({
        let syncing = syncing.clone();
        let update_settings = update_settings.clone();
        let pause_playback = pause_playback.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            pause_playback();
            let value = slider.value();
            update_settings(&|settings| {
                if settings.hide_during_silence.is_some() {
                    settings.hide_during_silence = Some(value);
                }
            });
        }
    });
    placement_section.body.append(&position_x.widget());
    placement_section.body.append(&position_y.widget());
    placement_section.body.append(&size_w.widget());
    placement_section.body.append(&size_h.widget());
    placement_section.body.append(&radius.widget());
    placement_section.body.append(&zoomed_scale.widget());
    camera_section.body.append(&delay.widget());
    camera_section.body.append(&mirror_row);
    camera_section.body.append(&silence_row);
    camera_section.body.append(&silence_seconds.widget());
    body.append(&placement_section.root);

    let split_section = sidebar_section(&t("Split"), true);
    let split_ratio = FillSlider::new_with_value_text(&t("Screen share"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    split_ratio.set_range(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
    split_ratio.set_increments(0.01, 0.05);
    split_ratio.connect_value_changed({
        let syncing = syncing.clone();
        let update_layouts = update_layouts.clone();
        let pause_playback = pause_playback.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            pause_playback();
            let value = slider.value();
            update_layouts(&|layouts| layouts.split_ratio = value);
        }
    });
    let split_auto_row = GtkBox::new(Orientation::Horizontal, 8);
    let split_auto_label = Label::new(Some(&t("Automatic split")));
    split_auto_label.add_css_class("recording-editor-zoom-classic-label");
    split_auto_label.set_xalign(0.0);
    split_auto_label.set_hexpand(true);
    let split_auto = sidebar_toggle(&t("Automatic split"));
    split_auto_row.append(&split_auto_label);
    split_auto_row.append(&split_auto);
    bind_switch(
        &split_auto,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_layouts = update_layouts.clone();
            move |active| update_layouts(&|layouts| layouts.split_auto = active)
        },
    );
    let split_flip_row = GtkBox::new(Orientation::Horizontal, 8);
    let split_flip_label = Label::new(Some(&t("Swap sides")));
    split_flip_label.add_css_class("recording-editor-zoom-classic-label");
    split_flip_label.set_xalign(0.0);
    split_flip_label.set_hexpand(true);
    let split_flip = sidebar_toggle(&t("Swap sides"));
    split_flip_row.append(&split_flip_label);
    split_flip_row.append(&split_flip);
    bind_switch(
        &split_flip,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_layouts = update_layouts.clone();
            move |active| update_layouts(&|layouts| layouts.split_flip = active)
        },
    );
    let split_padded_row = GtkBox::new(Orientation::Horizontal, 8);
    let split_padded_label = Label::new(Some(&t("Padded panes")));
    split_padded_label.add_css_class("recording-editor-zoom-classic-label");
    split_padded_label.set_xalign(0.0);
    split_padded_label.set_hexpand(true);
    let split_padded = sidebar_toggle(&t("Padded panes"));
    split_padded_row.append(&split_padded_label);
    split_padded_row.append(&split_padded);
    bind_switch(
        &split_padded,
        syncing.clone(),
        pause_playback.clone(),
        on_change.clone(),
        {
            let update_layouts = update_layouts.clone();
            move |active| update_layouts(&|layouts| layouts.split_padded = active)
        },
    );
    split_section.body.append(&split_ratio.widget());
    split_section.body.append(&split_auto_row);
    split_section.body.append(&split_flip_row);
    split_section.body.append(&split_padded_row);
    body.append(&split_section.root);

    let cutout_section = sidebar_section(&t("Cutout"), true);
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
        (&cutout_x, (|layouts: &mut LayoutSettings, value: f64| layouts.cutout_position_x = value) as fn(&mut LayoutSettings, f64)),
        (&cutout_size, |layouts, value| layouts.cutout_size = value),
        (&cutout_softness, |layouts, value| layouts.cutout_softness = value),
        (&cutout_inset, |layouts, value| layouts.cutout_inset = value),
    ] {
        slider.connect_value_changed({
            let syncing = syncing.clone();
            let update_layouts = update_layouts.clone();
            let pause_playback = pause_playback.clone();
            move |slider| {
                if syncing.get() {
                    return;
                }
                pause_playback();
                let value = slider.value();
                update_layouts(&|layouts| change(layouts, value));
            }
        });
    }
    cutout_section.body.append(&cutout_x.widget());
    cutout_section.body.append(&cutout_size.widget());
    cutout_section.body.append(&cutout_softness.widget());
    cutout_section.body.append(&cutout_inset.widget());
    body.append(&cutout_section.root);

    import.connect_clicked({
        let state = state.clone();
        let webcam = webcam.clone();
        let on_change = on_change.clone();
        let import_button = import.clone();
        move |_| {
            let window = import_button
                .root()
                .and_then(|root| root.downcast::<Window>().ok());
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
            let state = state.clone();
            let webcam = webcam.clone();
            let on_change = on_change.clone();
            chooser.connect_response(move |chooser, response| {
                let path = (response == ResponseType::Accept)
                    .then(|| chooser.file().and_then(|file| file.path()))
                    .flatten();
                chooser.hide();
                let Some(path) = path else {
                    return;
                };
                let (footage, seconds) = {
                    let mut guard = state.lock().unwrap();
                    guard.webcam_clip = Some(path.clone());
                    guard.webcam_settings = None;
                    guard.webcam_layouts = None;
                    guard.webcam_selected_cue = None;
                    (guard.footage_path(), guard.metadata.duration_seconds)
                };
                webcam.load_clip(Some(&footage), &path, seconds);
                on_change();
            });
            chooser.show();
        }
    });
    remove_clip.connect_clicked({
        let state = state.clone();
        let webcam = webcam.clone();
        let on_change = on_change.clone();
        move |_| {
            let (footage, seconds) = {
                let mut guard = state.lock().unwrap();
                guard.webcam_clip = None;
                guard.webcam_settings = None;
                guard.webcam_layouts = None;
                guard.webcam_selected_cue = None;
                (guard.footage_path(), guard.metadata.duration_seconds)
            };
            webcam.load(Some(&footage), seconds);
            on_change();
        }
    });

    let refresh = {
        let state = state.clone();
        let webcam = webcam.clone();
        let syncing = syncing.clone();
        Rc::new(move || {
            let has_track = webcam.has_track();
            let clip = state.lock().unwrap().webcam_clip.clone();
            let selected_cue = state.lock().unwrap().webcam_selected_cue;
            let settings = webcam.settings().unwrap_or_default();
            let layouts = webcam.layouts();
            let editing = selected_cue
                .and_then(|index| layouts.cues.get(index))
                .map(|cue| cue.layout)
                .unwrap_or(layouts.default_layout);
            let selected_valid = selected_cue.is_some_and(|index| index < layouts.cues.len());
            let frame_aspect = {
                let guard = state.lock().unwrap();
                f64::from(guard.metadata.width.max(1)) / f64::from(guard.metadata.height.max(1))
            };
            syncing.set(true);
            import.set_visible(true);
            remove_clip.set_visible(clip.is_some());
            clip_name.set_visible(clip.is_some());
            clip_name.set_text(
                &clip
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
            no_camera.set_visible(!has_track);
            let error = webcam.error();
            camera_error.set_visible(error.is_some());
            camera_error.set_text(error.as_deref().unwrap_or(""));
            camera_section.root.set_visible(has_track);
            layout_section.root.set_visible(has_track);
            placement_section.root.set_visible(has_track && editing == CameraLayout::CameraOverlay);
            split_section.root.set_visible(has_track && editing == CameraLayout::SplitScreen);
            cutout_section.root.set_visible(has_track && editing == CameraLayout::CameraCutout);
            enabled_row.set_sensitive(has_track);
            sync_switch(&enabled, settings.enabled);
            layout_status.set_text(&if selected_valid {
                let at = layouts
                    .cues
                    .get(selected_cue.unwrap_or(0))
                    .map(|cue| cue.at)
                    .unwrap_or(0.0);
                format!("{} {}", t("Change at"), format_clip_length(at))
            } else {
                t("Default layout")
            });
            for (layout, button) in &layout_buttons {
                button.set_active(*layout == editing);
            }
            delete_cue.set_visible(selected_valid);
            transition_slider.set_value(layouts.transition_seconds);
            transition_slider.set_sensitive(!layouts.cues.is_empty());
            position_x.set_value(settings.x);
            position_y.set_value(settings.y);
            size_w.set_value(settings.w);
            size_h.set_value(settings.h);
            radius.set_value(settings.radius);
            zoomed_scale.set_value(settings.zoomed_scale);
            delay.set_value(settings.delay_seconds);
            sync_switch(&mirror, settings.mirror);
            sync_switch(&silence, settings.hide_during_silence.is_some());
            silence_seconds.set_value(settings.hide_during_silence.unwrap_or(5.0));
            silence_seconds.set_sensitive(settings.hide_during_silence.is_some());
            split_ratio.set_value(
                if layouts.split_auto {
                    webcam.auto_split_share(frame_aspect)
                } else {
                    layouts.split_ratio
                },
            );
            split_ratio.set_sensitive(!layouts.split_auto);
            sync_switch(&split_auto, layouts.split_auto);
            sync_switch(&split_flip, layouts.split_flip);
            sync_switch(&split_padded, layouts.split_padded);
            cutout_x.set_value(layouts.cutout_position_x);
            cutout_size.set_value(layouts.cutout_size);
            cutout_softness.set_value(layouts.cutout_softness);
            cutout_inset.set_value(layouts.cutout_inset);
            syncing.set(false);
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

#[cfg(test)]
mod webcam_panel_tests {
    #[test]
    fn the_webcam_panel_has_import_layouts_and_placement_controls() {
        let source = include_str!("tool_sidebar_webcam.rs");
        for control in [
            "const WEBCAM_LAYOUTS:",
            "Import camera clip",
            "Add change",
            "Delete change",
            "Show camera",
            "Mirror camera",
            "Hide during silence",
            "Camera delay",
            "Automatic split",
            "Padded panes",
            "Cutout position",
            "set_layouts(layouts.clone())",
            "set_settings(settings)",
            "panel.add_css_class(\"recording-editor-zoom-panel\")",
            "scroll.set_propagate_natural_width(false)",
            "camera_section.root.set_visible(has_track)",
            "placement_section.root.set_visible(has_track && editing == CameraLayout::CameraOverlay)",
            "split_section.root.set_visible(has_track && editing == CameraLayout::SplitScreen)",
            "cutout_section.root.set_visible(has_track && editing == CameraLayout::CameraCutout)",
        ] {
            assert!(source.contains(control), "the Webcam panel needs {control}");
        }
    }
}
