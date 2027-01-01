use super::timeline_card::{select_video, select_zoom};
use super::tool_section::Glyph;
use crate::recording::editor::webcam::{CameraLayout, WebcamModel};
use crate::recording::editor::redaction::{
    redaction_group_timecode, scan_found_label, RedactionKind, RedactionNotice, ScanTargets,
};

#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Video(usize),
    Zoom(usize),
    Redact(usize),
    RemoveFinding(usize),
    Audio,
    Music,
    Webcam,
    WebcamCue(usize),
}

#[derive(PartialEq)]
struct LayerList {
    duration: f64,
    videos: Vec<(usize, f64)>,
    zooms: Vec<(usize, f64, ZoomMode)>,
    masks: Vec<(usize, RedactionKind, usize, f64)>,
    scanning: bool,
    audio: bool,
    music: bool,
    webcam: Option<Vec<(usize, CameraLayout, f64)>>,
}

impl LayerList {
    fn from_state(state: &VideoEditState, webcam: &WebcamModel) -> Self {
        let slots = state.placed_segment_slots();
        let videos = slots.iter().map(|&(i, start, _, _)| (i, start)).collect();
        let mut zooms: Vec<_> = state
            .zoom_clips
            .iter()
            .enumerate()
            .map(|(i, clip)| (i, clip.start, clip.mode))
            .collect();
        zooms.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut masks = Vec::new();
        let mut counts = [0; 3];
        for (index, mask) in state.redactions.iter().enumerate() {
            if super::timeline_card::redaction_kind_is_replaced_by_scan(state, mask.kind) {
                continue;
            }
            let Some((at, _)) =
                super::redaction_panel::first_visible_in_slots(state, index, &slots)
            else {
                continue;
            };
            let slot = match mask.kind {
                RedactionKind::Face => 0,
                RedactionKind::Text => 1,
                RedactionKind::Manual => 2,
            };
            counts[slot] += 1;
            masks.push((index, mask.kind, counts[slot], at));
        }
        masks.sort_by(|a, b| a.3.total_cmp(&b.3));
        if state.selected_tool == EditorTool::Redact
            && masks
                .iter()
                .any(|entry| state.redact.mask_filter.includes(entry.1))
        {
            masks.retain(|entry| state.redact.mask_filter.includes(entry.1));
        }
        Self {
            duration: state.composition_duration(),
            videos,
            zooms,
            masks,
            scanning: super::redaction_panel::redaction_scanning(state),
            audio: state.has_audio_track(),
            music: state.sound.background_file.is_some(),
            webcam: webcam.has_track().then(|| {
                webcam
                    .layouts()
                    .clamped()
                    .cues
                    .into_iter()
                    .enumerate()
                    .map(|(index, cue)| (index, cue.layout, cue.at))
                    .collect()
            }),
        }
    }
}

fn layer_row(icon: Option<Glyph>, name: &str, detail: &str) -> (Button, GtkBox) {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("video-layer-row");
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_hexpand(true);
    if let Some(icon) = icon {
        row.append(&icon.widget());
    }
    let label = Label::new(Some(name));
    label.set_hexpand(true);
    label.set_halign(Align::Fill);
    label.set_xalign(0.0);
    label.set_max_width_chars(1);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&label);
    let time = Label::new(Some(detail));
    time.add_css_class("video-layer-detail");
    time.set_xalign(1.0);
    time.set_single_line_mode(true);
    time.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    time.set_width_chars(7);
    time.set_max_width_chars(7);
    row.append(&time);
    button.set_child(Some(&row));
    (button, row)
}

fn group_rows(
    body: &GtkBox,
    glyph: Glyph,
    title: &str,
    count: usize,
    expanded: Rc<Cell<bool>>,
) -> (Button, GtkBox) {
    let clips = GtkBox::new(Orientation::Vertical, 0);
    clips.set_margin_start(ui_px(26.0));
    clips.add_css_class("video-layer-children");
    clips.set_visible(expanded.get());
    let detail = if matches!(glyph, Glyph::Mask | Glyph::Webcam) {
        count.to_string()
    } else if count == 1 {
        t("1 clip")
    } else {
        tfmt("{count} clips", &[("count", &count.to_string())])
    };
    let (group, row) = layer_row(Some(glyph), title, &detail);
    let icon = |show| {
        if show {
            icon_names::CHEVRON_DOWN_REGULAR
        } else {
            icon_names::CHEVRON_RIGHT_REGULAR
        }
    };
    let chevron = Image::from_icon_name(icon(expanded.get()));
    chevron.set_pixel_size(ui_px(12.0));
    row.append(&chevron);
    group.connect_clicked({
        let clips = clips.clone();
        move |_| {
            let show = !expanded.get();
            expanded.set(show);
            clips.set_visible(show);
            chevron.set_icon_name(Some(icon(show)));
        }
    });
    body.append(&group);
    body.append(&clips);
    (group, clips)
}

fn layer_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0).floor() as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn zoom_name(mode: ZoomMode) -> String {
    match mode {
        ZoomMode::Auto => t("Auto zoom"),
        ZoomMode::Manual => t("Manual zoom"),
    }
}

fn webcam_layout_name(layout: CameraLayout) -> String {
    match layout {
        CameraLayout::CameraOverlay => t("Bubble"),
        CameraLayout::SplitScreen => t("Split"),
        CameraLayout::CameraCutout => t("Cutout"),
        CameraLayout::FullscreenCamera => t("Camera"),
        CameraLayout::ScreenOnly => t("Screen"),
    }
}

fn populate_layers(
    body: &GtkBox,
    list: &LayerList,
    expanded: &[Rc<Cell<bool>>; 4],
    open: Rc<dyn Fn(Layer)>,
    music_picker: &Button,
) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }
    let heading = GtkBox::new(Orientation::Horizontal, 7);
    heading.add_css_class("video-layer-heading");
    heading.append(&Label::new(Some(&t("Layers"))));
    let duration = Label::new(Some(&layer_time(list.duration)));
    duration.add_css_class("dim-label");
    duration.set_hexpand(true);
    duration.set_xalign(1.0);
    heading.append(&duration);
    body.append(&heading);

    let add = |parent: &GtkBox, icon, name: String, start: f64, layer| {
        let (button, _) = layer_row(icon, &name, &layer_time(start));
        let open = open.clone();
        button.connect_clicked(move |_| open(layer));
        parent.append(&button);
    };
    if !list.videos.is_empty() {
        let (_, clips) = group_rows(
            body,
            Glyph::Clips,
            &t("Video clips"),
            list.videos.len(),
            expanded[0].clone(),
        );
        for (n, &(i, start)) in list.videos.iter().enumerate() {
            add(
                &clips,
                Some(Glyph::Video),
                format!("{} {}", t("Video"), n + 1),
                start,
                Layer::Video(i),
            );
        }
    }
    if !list.zooms.is_empty() {
        let (_, clips) = group_rows(
            body,
            Glyph::Zoom,
            &t("Zoom"),
            list.zooms.len(),
            expanded[1].clone(),
        );
        for &(i, start, mode) in &list.zooms {
            add(
                &clips,
                Some(Glyph::ZoomClip),
                zoom_name(mode),
                start,
                Layer::Zoom(i),
            );
        }
    }
    if !list.masks.is_empty() {
        let (group, clips) = group_rows(
            body,
            Glyph::Mask,
            &t("Redact"),
            list.masks.len(),
            expanded[2].clone(),
        );
        let faces = list
            .masks
            .iter()
            .filter(|entry| entry.1 == RedactionKind::Face)
            .count();
        let texts = list
            .masks
            .iter()
            .filter(|entry| entry.1 == RedactionKind::Text)
            .count();
        if !list.scanning && faces + texts > 0 {
            let targets = ScanTargets {
                faces: faces > 0,
                text: texts > 0,
            };
            group.set_tooltip_text(Some(&scan_found_label(targets, (faces, texts))));
        }
        for &(index, kind, number, start) in &list.masks {
            let (glyph, label) = match kind {
                RedactionKind::Face => (Glyph::Face, t("Face")),
                RedactionKind::Text => (Glyph::Text, t("Text")),
                RedactionKind::Manual => (Glyph::Redact, t("Mask")),
            };
            let row = GtkBox::new(Orientation::Horizontal, 2);
            let (seek, _) = layer_row(
                Some(glyph),
                &format!("{label} {number}"),
                &layer_time(start),
            );
            seek.set_hexpand(true);
            seek.set_tooltip_text(Some(&format!(
                "{label} {number} · {}",
                redaction_group_timecode(start)
            )));
            seek.connect_clicked({
                let open = open.clone();
                move |_| open(Layer::Redact(index))
            });
            let remove = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
            remove.set_has_frame(false);
            remove.add_css_class("video-finding-delete");
            remove.set_tooltip_text(Some(&format!(
                "{} · {label} {number}",
                t("Delete redaction")
            )));
            remove.set_sensitive(!list.scanning);
            remove.connect_clicked({
                let open = open.clone();
                move |_| open(Layer::RemoveFinding(index))
            });
            row.append(&seek);
            row.append(&remove);
            clips.append(&row);
        }
    }
    if let Some(cues) = &list.webcam {
        let (group, clips) = group_rows(
            body,
            Glyph::Webcam,
            &t("Webcam"),
            cues.len(),
            expanded[3].clone(),
        );
        group.connect_clicked({
            let open = open.clone();
            move |_| open(Layer::Webcam)
        });
        for &(index, layout, start) in cues {
            add(
                &clips,
                Some(Glyph::CameraCue(layout)),
                webcam_layout_name(layout),
                start,
                Layer::WebcamCue(index),
            );
        }
    }
    if list.audio {
        add(body, Some(Glyph::Audio), t("Audio"), 0.0, Layer::Audio);
    }
    if list.music {
        add(body, Some(Glyph::Music), t("Music"), 0.0, Layer::Music);
    } else {
        let (button, _) = layer_row(Some(Glyph::AddMusic), &t("Add music"), "");
        button.add_css_class("video-layer-import");
        let picker = music_picker.clone();
        button.connect_clicked(move |_| picker.emit_clicked());
        body.append(&button);
    }
}

fn clear_layer(state: &mut VideoEditState) {
    state.selected_tool = EditorTool::Timeline;
    state.selected_segment = None;
    state.selected_zoom = None;
    state.webcam_selected_cue = None;
    state.redact.selected = None;
    state.redact.selected_group = None;
    state.redact.drawing = false;
}

fn selected_layer(s: &VideoEditState) -> Option<Layer> {
    match s.selected_tool {
        EditorTool::Audio if s.has_audio_track() && !s.audio_locked => Some(Layer::Audio),
        EditorTool::Music if s.sound.background_file.is_some() => Some(Layer::Music),
        EditorTool::Timeline if s.selected_zoom.is_some() && !s.zoom_locked => {
            s.selected_zoom.map(Layer::Zoom)
        }
        EditorTool::Timeline if s.selected_zoom.is_none() && !s.video_locked => {
            s.selected_segment.map(Layer::Video)
        }
        _ => None,
    }
}

fn confirm_delete(
    parent: &gtk4::ApplicationWindow,
    target: Layer,
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) {
    let (title, message) = match target {
        Layer::Video(_) => (
            t("Delete video clip?"),
            t("This removes the clip from the timeline. Your original recording stays intact."),
        ),
        Layer::Zoom(_) => (
            t("Delete zoom?"),
            t("This removes the selected zoom from the timeline."),
        ),
        Layer::Audio => (
            t("Delete audio track?"),
            t("This removes the recording’s audio from every clip."),
        ),
        Layer::Music => (
            t("Remove music?"),
            t("This removes the background music from the project."),
        ),
        Layer::RemoveFinding(_) => (
            t("Delete redaction?"),
            t("The content covered by this mask will be visible in the exported video."),
        ),
        Layer::Redact(_) | Layer::Webcam | Layer::WebcamCue(_) => return,
    };
    let (source, revision) = {
        let s = state.lock().unwrap();
        (s.redact.source.clone(), s.redact.revision)
    };
    super::dialogs::confirm_action(parent, &title, &message, true, move || {
        let mut s = state.lock().unwrap();
        if !Arc::ptr_eq(&source, &s.redact.source) {
            return;
        }
        if let Layer::RemoveFinding(index) = target {
            if s.redact.revision != revision
                || super::redaction_panel::redaction_scanning(&s)
                || index >= s.redactions.len()
            {
                return;
            }
            s.record_redaction_edit();
            s.redactions.remove(index);
            s.redact.selected = None;
            s.redact.selected_group = None;
            s.redact.notice = None;
        } else {
            if selected_layer(&s) != Some(target) {
                return;
            }
            match target {
                Layer::Audio => s.remove_audio_track(),
                Layer::Music => s.sound.background_file = None,
                Layer::Video(_) => s.remove_selected_clip(),
                Layer::Zoom(_) => s.remove_selected_zoom(),
                _ => return,
            }
            clear_layer(&mut s);
        }
        drop(s);
        on_change();
    });
}

fn build_layers(
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    webcam: Rc<WebcamModel>,
    on_change: Rc<dyn Fn()>,
    pause: PausePlayback,
    zoom: ScrolledWindow,
) -> ToolSidebar {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);
    root.set_hexpand(false);
    root.set_size_request(
        ui_px_i(TOOL_SIDEBAR_WIDTH),
        -1,
    );
    let body = GtkBox::new(Orientation::Vertical, 0);
    body.add_css_class("video-layers");
    let list = sidebar_scroll(&body);
    root.append(&list);
    let empty = Label::new(Some(&t("Open a video to see its layers")));
    empty.set_wrap(true);
    empty.set_max_width_chars(24);
    empty.add_css_class("dim-label");
    empty.set_margin_top(ui_px(24.0));
    root.append(&empty);

    let header = GtkBox::new(Orientation::Horizontal, 6);
    header.add_css_class("video-layer-heading");
    let close = Button::from_icon_name("window-close-symbolic");
    close.set_tooltip_text(Some(&t("Back to layers")));
    let title = Label::new(None);
    title.set_hexpand(true);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let delete = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    header.append(&close);
    header.append(&title);
    delete.add_css_class("video-layer-delete");
    header.append(&delete);
    root.append(&header);

    let webcam_bindings =
        WebcamBindings::new(state.clone(), webcam.clone(), on_change.clone(), pause.clone());
    let clip = build_clip_scope_page(state.clone(), on_change.clone(), pause.clone());
    let (audio, music_picker) =
        build_sound_scope_page(state.clone(), on_change.clone(), pause.clone());
    let camera_scope = build_camera_scope_page(webcam_bindings.clone());
    let webcam_scope = build_webcam_scope_page(webcam_bindings.clone());
    let video = sidebar_scroll(&clip.widget);
    let sound = sidebar_scroll(&audio.widget);
    let camera_view = sidebar_scroll(&camera_scope.widget);
    let webcam_view = sidebar_scroll(&webcam_scope.widget);
    root.append(&video);
    root.append(&zoom);
    root.append(&sound);
    root.append(&camera_view);
    root.append(&webcam_view);

    close.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| {
            clear_layer(&mut state.lock().unwrap());
            on_change();
        }
    });
    delete.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        let pause = pause.clone();
        let webcam_bindings = webcam_bindings.clone();
        move |button| {
            let Some(parent) = button.root().and_downcast::<gtk4::ApplicationWindow>() else {
                return;
            };
            pause();
            let target = selected_layer(&state.lock().unwrap());
            if let Some(target) = target {
                confirm_delete(&parent, target, state.clone(), on_change.clone());
                return;
            }
            let selection = state.lock().unwrap().webcam_selected_cue;
            if selection == Some(WEBCAM_CAMERA_SELECTION) {
                webcam_bindings.confirm_remove_clip(button);
            } else if let Some(index) = selection.filter(|&index| index != WEBCAM_CAMERA_SELECTION) {
                webcam_bindings.delete_cue_at(index);
            }
        }
    });

    let open: Rc<dyn Fn(Layer)> = {
        let state = state.clone();
        let pause = pause.clone();
        let on_change = on_change.clone();
        let owner = root.downgrade();
        let webcam_bindings = webcam_bindings.clone();
        Rc::new(move |layer| {
            if let Layer::Webcam = layer {
                webcam_bindings.select_camera();
                return;
            }
            if let Layer::WebcamCue(index) = layer {
                webcam_bindings.select_cue(index);
                return;
            }
            if let Layer::Redact(index) = layer {
                pause();
                let target = {
                    let mut s = state.lock().unwrap();
                    let Some((at, source)) =
                        super::redaction_panel::first_visible_target(&s, index)
                    else {
                        return;
                    };
                    s.playhead_seconds = at;
                    s.redact.selected_group = None;
                    s.redact.selected = Some(index);
                    s.redact.drawing = false;
                    s.set_add_zoom_tool(false);
                    source
                };
                if let Some(player) = media.borrow().as_ref() {
                    player.seek((target * 1_000_000.).round() as i64);
                }
                on_change();
                return;
            }
            if let Layer::RemoveFinding(_) = layer {
                if let Some(parent) = owner
                    .upgrade()
                    .and_then(|root| root.root())
                    .and_downcast::<gtk4::ApplicationWindow>()
                {
                    pause();
                    confirm_delete(&parent, layer, state.clone(), on_change.clone());
                }
                return;
            }
            pause();
            let mut s = state.lock().unwrap();
            clear_layer(&mut s);
            s.set_add_zoom_tool(false);
            match layer {
                Layer::Video(i) => select_video(&mut s, Some(i)),
                Layer::Zoom(i) => select_zoom(&mut s, Some(i)),
                Layer::Music => s.selected_tool = EditorTool::Music,
                Layer::Audio => s.selected_tool = EditorTool::Audio,
                Layer::Redact(_) | Layer::RemoveFinding(_) | Layer::Webcam | Layer::WebcamCue(_) => {
                    unreachable!()
                }
            }
            drop(s);
            on_change();
        })
    };

    let expanded = std::array::from_fn(|_| Rc::new(Cell::new(true)));
    let previous = RefCell::new(None);
    let document = RefCell::new(state.lock().unwrap().redact.source.clone());
    let webcam = webcam.clone();
    let refresh = Rc::new(move || {
        let mut s = state.lock().unwrap();
        if !Arc::ptr_eq(&document.borrow(), &s.redact.source) {
            document.replace(s.redact.source.clone());
            previous.take();
            for group in &expanded {
                group.set(true);
            }
        }
        let loaded = s.has_source_video();
        let redacting = loaded && s.selected_tool == EditorTool::Redact;
        if !redacting {
            s.redact.drawing = false;
        }
        let listening = loaded && s.selected_tool == EditorTool::Audio && s.has_audio_track();
        let music =
            loaded && s.selected_tool == EditorTool::Music && s.sound.background_file.is_some();
        let timeline = loaded && s.selected_tool == EditorTool::Timeline;
        let selected_zoom = s.selected_zoom_clip().filter(|_| timeline);
        let zooming = selected_zoom.is_some();
        let editing = timeline && !zooming && s.selected_segment.is_some();
        let webcam_layouts = webcam.layouts().clamped();
        let webcam_selection = s.webcam_selected_cue;
        let webcam_camera = timeline
            && !zooming
            && !editing
            && webcam_selection == Some(WEBCAM_CAMERA_SELECTION)
            && webcam.has_track();
        // A recorded camera is part of the recording, so it offers no removal.
        let recorded_camera = webcam_camera && s.webcam_clip.is_none();
        let webcam_cue = timeline
            && !zooming
            && !editing
            && webcam_selection
                .filter(|&index| index != WEBCAM_CAMERA_SELECTION)
                .is_some_and(|index| index < webcam_layouts.cues.len())
            && webcam.has_track();
        let settings = if listening {
            Some((
                t("Audio Settings"),
                t("Remove audio track"),
                !s.audio_locked,
            ))
        } else if music {
            Some((t("Music Settings"), t("Remove music"), true))
        } else if let Some(clip) = selected_zoom {
            Some((zoom_name(clip.mode), t("Delete zoom"), !s.zoom_locked))
        } else if editing {
            Some((t("Video Settings"), t("Delete video clip"), !s.video_locked))
        } else if webcam_camera {
            Some((t("Camera Settings"), t("Remove camera clip"), true))
        } else if webcam_cue {
            Some((t("Webcam Settings"), t("Delete this change"), true))
        } else {
            None
        };
        let snapshot =
            (loaded && settings.is_none()).then(|| LayerList::from_state(&s, &webcam));
        if matches!(s.redact.notice, Some(RedactionNotice::Empty))
            && !super::redaction_panel::redaction_scanning(&s)
            && body.is_sensitive()
        {
            if let Some(parent) = body.root().and_downcast::<gtk4::ApplicationWindow>() {
                let targets = match s.redact.mask_filter {
                    crate::recording::editor::redaction::RedactionKindFilter::Face => ScanTargets {
                        faces: true,
                        text: false,
                    },
                    crate::recording::editor::redaction::RedactionKindFilter::Text => ScanTargets {
                        faces: false,
                        text: true,
                    },
                    _ => s.redact.scanned,
                };
                let source = s.redact.source.clone();
                s.redact.notice = None;
                drop(s);
                let state = state.clone();
                let on_change = on_change.clone();
                let pause = pause.clone();
                super::dialogs::confirm_action(
                    &parent,
                    &t("Nothing private found"),
                    &t("The scan found no matching content. Use Manual to cover anything it missed."),
                    false,
                    move || {
                        if Arc::ptr_eq(&source, &state.lock().unwrap().redact.source) {
                            super::redaction_panel::start_redaction_scan(state.clone(), on_change.clone(), pause.clone(), targets, targets);
                        }
                    }
                );
            } else {
                drop(s);
            }
        } else {
            drop(s);
        }
        empty.set_visible(!loaded);
        list.set_visible(snapshot.is_some());
        header.set_visible(settings.is_some());
        delete.set_visible(!recorded_camera);
        video.set_visible(editing);
        zoom.set_visible(zooming);
        sound.set_visible(listening || music);
        camera_view.set_visible(webcam_camera);
        webcam_view.set_visible(webcam_cue);
        if let Some((name, action, enabled)) = settings {
            title.set_text(&name);
            delete.set_tooltip_text(Some(&action));
            delete.set_sensitive(enabled);
        }
        if let Some(snapshot) = snapshot {
            // Playback also refreshes the sidebar. Keep the focused row and scroll position.
            if previous.borrow().as_ref() != Some(&snapshot) {
                populate_layers(&body, &snapshot, &expanded, open.clone(), &music_picker);
                previous.replace(Some(snapshot));
            }
        } else if editing {
            (clip.refresh)();
        } else if listening || music {
            (audio.refresh)();
        } else if webcam_camera {
            (camera_scope.refresh)();
        } else if webcam_cue {
            (webcam_scope.refresh)();
        }
    });
    ToolSidebar {
        widget: root,
        refresh,
    }
}
