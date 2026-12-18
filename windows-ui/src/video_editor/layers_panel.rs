//! The right-hand Layers inspector: the project's layer groups and the
//! selected clip, zoom, sound or redaction settings.

use super::clips_panel::{build_clips_panel, ClipsPanels};
use super::glyphs::Glyph;
use super::side_panel::{build_zoom_panel, TOOL_COLUMN_WIDTH};
use super::timeline::{LayersState, Timeline, ZoomMode};
use crate::capture::editor::window::icon_names;
use crate::i18n::{t, tfmt};
use crate::recording::editor::redaction::RedactionKind;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, Image, Label, Orientation, PolicyType,
    ScrolledWindow,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum LayerView {
    Layers,
    Video,
    Zoom,
    Audio,
    Music,
}

#[derive(Clone, Copy, PartialEq)]
enum LocalSelection {
    None,
    Audio,
    Music,
}

pub(super) struct LayersPanel {
    pub(super) widget: GtkBox,
    pub(super) refresh: Rc<dyn Fn()>,
}

fn sidebar_scroll(body: &GtkBox) -> ScrolledWindow {
    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-zoom-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(body));
    scroll
}

fn layer_row(icon: Option<Glyph>, name: &str, detail: &str) -> (Button, GtkBox) {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("video-layer-row");
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_hexpand(true);
    if let Some(icon) = icon {
        let widget = icon.widget();
        widget.set_content_width(14);
        widget.set_content_height(14);
        row.append(&widget);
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
    clips.set_margin_start(26);
    clips.add_css_class("video-layer-children");
    clips.set_visible(expanded.get());
    let detail = if matches!(glyph, Glyph::Mask) {
        count.to_string()
    } else if count == 1 {
        t("1 clip")
    } else {
        tfmt("{count} clips", &[("count", &count.to_string())])
    };
    let (group, row) = layer_row(Some(glyph), title, &detail);
    let icon = |show: bool| {
        if show {
            "chevron-down-regular"
        } else {
            "chevron-right-regular"
        }
    };
    let chevron = Image::from_icon_name(icon(expanded.get()));
    chevron.set_pixel_size(12);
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

fn mask_glyph(kind: RedactionKind) -> Glyph {
    match kind {
        RedactionKind::Face => Glyph::Face,
        RedactionKind::Text => Glyph::Text,
        RedactionKind::Manual => Glyph::Mask,
    }
}

fn populate_layers(
    body: &GtkBox,
    state: &LayersState,
    expanded: &[Rc<Cell<bool>>; 3],
    timeline: &Timeline,
    local: &Rc<RefCell<LocalSelection>>,
    music_picker: &Button,
) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }
    let heading = GtkBox::new(Orientation::Horizontal, 7);
    heading.add_css_class("video-layer-heading");
    heading.append(&Label::new(Some(&t("Layers"))));
    let duration = Label::new(Some(&layer_time(state.duration)));
    duration.add_css_class("dim-label");
    duration.set_hexpand(true);
    duration.set_xalign(1.0);
    heading.append(&duration);
    body.append(&heading);

    let add_layer =
        |parent: &GtkBox, icon: Glyph, name: String, start: f64, select: Rc<dyn Fn()>| {
            let (button, _) = layer_row(Some(icon), &name, &layer_time(start));
            button.connect_clicked(move |_| select());
            parent.append(&button);
        };

    if !state.videos.is_empty() {
        let (_, clips) = group_rows(
            body,
            Glyph::Clips,
            &t("Video clips"),
            state.videos.len(),
            expanded[0].clone(),
        );
        for (number, &(index, start)) in state.videos.iter().enumerate() {
            let timeline = timeline.clone();
            let local = local.clone();
            add_layer(
                &clips,
                Glyph::Video,
                format!("{} {}", t("Video"), number + 1),
                start,
                Rc::new(move || {
                    *local.borrow_mut() = LocalSelection::None;
                    timeline.select_layer_video(Some(index));
                }),
            );
        }
    }
    if !state.zooms.is_empty() {
        let (_, clips) = group_rows(
            body,
            Glyph::Zoom,
            &t("Zoom"),
            state.zooms.len(),
            expanded[1].clone(),
        );
        for &(index, start, mode) in &state.zooms {
            let timeline = timeline.clone();
            let local = local.clone();
            add_layer(
                &clips,
                Glyph::ZoomClip,
                zoom_name(mode),
                start,
                Rc::new(move || {
                    *local.borrow_mut() = LocalSelection::None;
                    timeline.select_layer_zoom(Some(index));
                }),
            );
        }
    }
    if !state.masks.is_empty() {
        let (_, clips) = group_rows(
            body,
            Glyph::Mask,
            &t("Redact"),
            state.masks.len(),
            expanded[2].clone(),
        );
        for mask in &state.masks {
            let row = GtkBox::new(Orientation::Horizontal, 2);
            let (seek, _) = layer_row(
                Some(mask_glyph(mask.kind)),
                &mask.title,
                &layer_time(mask.start),
            );
            seek.set_hexpand(true);
            seek.connect_clicked({
                let timeline = timeline.clone();
                let local = local.clone();
                let index = mask.index;
                move |_| {
                    *local.borrow_mut() = LocalSelection::None;
                    timeline.select_layer_redaction(index);
                }
            });
            let remove = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
            remove.set_has_frame(false);
            remove.add_css_class("video-finding-delete");
            remove.set_tooltip_text(Some(&format!("{} · {}", t("Delete redaction"), mask.title)));
            remove.set_sensitive(!state.scanning);
            remove.connect_clicked({
                let timeline = timeline.clone();
                let index = mask.index;
                move |_| {
                    timeline.delete_redaction(index);
                }
            });
            row.append(&seek);
            row.append(&remove);
            clips.append(&row);
        }
    }
    if state.audio {
        let timeline = timeline.clone();
        let local = local.clone();
        add_layer(
            body,
            Glyph::Audio,
            t("Audio"),
            0.0,
            Rc::new(move || {
                *local.borrow_mut() = LocalSelection::Audio;
                timeline.clear_inspector_selection();
            }),
        );
    }
    if state.music {
        let timeline = timeline.clone();
        let local = local.clone();
        add_layer(
            body,
            Glyph::Music,
            t("Music"),
            0.0,
            Rc::new(move || {
                *local.borrow_mut() = LocalSelection::Music;
                timeline.clear_inspector_selection();
            }),
        );
    } else {
        let (button, _) = layer_row(Some(Glyph::AddMusic), &t("Add music"), "");
        button.add_css_class("video-layer-import");
        button.connect_clicked({
            let timeline = timeline.clone();
            let local = local.clone();
            let picker = music_picker.clone();
            move |_| {
                *local.borrow_mut() = LocalSelection::Music;
                timeline.clear_inspector_selection();
                picker.emit_clicked();
            }
        });
        body.append(&button);
    }
}

pub(super) fn build_layers_panel(
    scale: f64,
    window: &ApplicationWindow,
    timeline: Timeline,
) -> LayersPanel {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);
    root.set_hexpand(false);
    root.set_size_request((TOOL_COLUMN_WIDTH as f64 * scale).round() as i32, -1);

    let body = GtkBox::new(Orientation::Vertical, 0);
    body.add_css_class("video-layers");
    let list = sidebar_scroll(&body);
    root.append(&list);

    let empty = Label::new(Some(&t("Open a video to see its layers")));
    empty.set_wrap(true);
    empty.set_max_width_chars(24);
    empty.add_css_class("dim-label");
    empty.set_margin_top(24);
    root.append(&empty);

    let header = GtkBox::new(Orientation::Horizontal, 6);
    header.add_css_class("video-layer-heading");
    let close = Button::from_icon_name("window-close-symbolic");
    close.set_tooltip_text(Some(&t("Back to layers")));
    let title = Label::new(None);
    title.set_hexpand(true);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let delete = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    delete.add_css_class("video-layer-delete");
    header.append(&close);
    header.append(&title);
    header.append(&delete);
    root.append(&header);

    let ClipsPanels {
        clip: clip_page,
        sound: sound_page,
        music_picker,
        refresh: clips_refresh,
    } = build_clips_panel(scale, window, timeline.clone());
    let (zoom_panel, refresh_zoom) = build_zoom_panel(scale, timeline.clone());
    root.append(&zoom_panel);
    root.append(&clip_page);
    root.append(&sound_page);

    let local = Rc::new(RefCell::new(LocalSelection::None));
    let view = Rc::new(Cell::new(LayerView::Layers));

    close.connect_clicked({
        let timeline = timeline.clone();
        let local = local.clone();
        move |_| {
            *local.borrow_mut() = LocalSelection::None;
            timeline.clear_layer_selection();
        }
    });
    delete.connect_clicked({
        let timeline = timeline.clone();
        let local = local.clone();
        let view = view.clone();
        move |_| match view.get() {
            LayerView::Video => {
                if let Some(index) = timeline.layers_state().selected_video {
                    timeline.delete_layer_video(index);
                }
            }
            LayerView::Zoom => {
                if let Some(index) = timeline.layers_state().selected_zoom {
                    timeline.delete_layer_zoom(index);
                }
            }
            LayerView::Audio => {
                *local.borrow_mut() = LocalSelection::None;
                timeline.remove_audio_layer();
                timeline.clear_inspector_selection();
            }
            LayerView::Music => {
                *local.borrow_mut() = LocalSelection::None;
                timeline.remove_music_layer();
                timeline.clear_inspector_selection();
            }
            LayerView::Layers => {}
        }
    });

    let expanded = std::array::from_fn(|_| Rc::new(Cell::new(true)));
    let previous = RefCell::new(None);
    let last_media = Cell::new(false);
    let refresh = {
        let timeline = timeline.clone();
        let local = local.clone();
        let view = view.clone();
        Rc::new(move || {
            let state = timeline.layers_state();
            let mut local_selection = *local.borrow();
            if !state.audio && local_selection == LocalSelection::Audio {
                local_selection = LocalSelection::None;
            }
            if !state.music && local_selection == LocalSelection::Music {
                local_selection = LocalSelection::None;
            }
            *local.borrow_mut() = local_selection;
            if state.selected_zoom.is_some() || state.selected_video.is_some() {
                *local.borrow_mut() = LocalSelection::None;
            }
            let current = if !state.has_media {
                LayerView::Layers
            } else if state.selected_zoom.is_some() {
                LayerView::Zoom
            } else if state.selected_video.is_some() {
                LayerView::Video
            } else {
                match *local.borrow() {
                    LocalSelection::Audio if state.audio => LayerView::Audio,
                    LocalSelection::Music if state.music => LayerView::Music,
                    _ => LayerView::Layers,
                }
            };
            view.set(current);
            if last_media.replace(state.has_media) && !state.has_media {
                previous.borrow_mut().take();
            }
            let loaded = state.has_media;
            empty.set_visible(!loaded);
            list.set_visible(loaded && current == LayerView::Layers);
            header.set_visible(loaded && current != LayerView::Layers);
            clip_page.set_visible(loaded && current == LayerView::Video);
            sound_page
                .set_visible(loaded && matches!(current, LayerView::Audio | LayerView::Music));
            zoom_panel.set_visible(loaded && current == LayerView::Zoom);
            delete.set_sensitive(true);

            match current {
                LayerView::Layers => {
                    if previous.borrow().as_ref() != Some(&state) {
                        populate_layers(&body, &state, &expanded, &timeline, &local, &music_picker);
                        previous.replace(Some(state));
                    }
                }
                LayerView::Video => {
                    title.set_text(&t("Video Settings"));
                    delete.set_tooltip_text(Some(&t("Delete video clip")));
                    delete.set_visible(true);
                }
                LayerView::Zoom => {
                    let mode = state
                        .selected_zoom
                        .and_then(|index| state.zooms.iter().find(|(i, _, _)| *i == index))
                        .map(|(_, _, mode)| *mode);
                    title.set_text(&mode.map(zoom_name).unwrap_or_else(|| t("Zoom")));
                    delete.set_tooltip_text(Some(&t("Delete zoom")));
                    delete.set_visible(true);
                }
                LayerView::Audio => {
                    title.set_text(&t("Audio Settings"));
                    delete.set_tooltip_text(Some(&t("Remove audio track")));
                    delete.set_visible(true);
                }
                LayerView::Music => {
                    title.set_text(&t("Music Settings"));
                    delete.set_tooltip_text(Some(&t("Remove music")));
                    delete.set_visible(true);
                }
            }

            (clips_refresh)();
            (refresh_zoom)();
        }) as Rc<dyn Fn()>
    };

    LayersPanel {
        widget: root,
        refresh,
    }
}
