use super::dialogs;
use super::export_flow;
use crate::capture::editor::ui_support::ui_px;
use crate::i18n::t;
use crate::recording::editor::export_rate;
use crate::recording::editor::export_settings::{Codec, ExportSettings, HardwarePreference};
use crate::recording::editor::hardware_encode;
use crate::recording::editor::model::{format_size, VideoEditState};
use gtk4::{
    gdk, glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, EventControllerKey,
    Image, Label, Orientation, ScrolledWindow, ToggleButton,
};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportAction {
    SaveToFile,
    CopyToClipboard,
}

const RESOLUTION_CHOICES: [Option<u32>; 4] = [None, Some(720), Some(1080), Some(2160)];
const FPS_CHOICES: [Option<u32>; 4] = [None, Some(60), Some(30), Some(24)];
pub(in crate::recording::editor) const QUALITY_CHOICES: [(u32, &str, &str); 4] = [
    (
        14,
        "Maximum",
        "Near-lossless. Best for archiving or editing further, with the largest files.",
    ),
    (
        24,
        "High",
        "Sharp detail at a moderate size. A good default for sharing.",
    ),
    (
        30,
        "Balanced",
        "Smaller files for websites, docs, and chat, with little visible loss.",
    ),
    (
        42,
        "Compact",
        "The smallest files. Fine detail and small text may soften.",
    ),
];

pub(in crate::recording::editor) fn nearest_quality_index(project_crf: u32) -> usize {
    QUALITY_CHOICES
        .iter()
        .enumerate()
        .min_by_key(|(_, (crf, _, _))| (*crf as i64 - project_crf as i64).abs())
        .map(|(index, _)| index)
        .unwrap_or(1)
}

pub(in crate::recording::editor) fn selected_crf(
    project_initial: usize,
    selected: usize,
) -> Option<u32> {
    (selected != project_initial).then_some(QUALITY_CHOICES[selected].0)
}

fn fps_text(fps: f64) -> String {
    if (fps - fps.round()).abs() < 0.01 {
        format!("{} FPS", fps.round() as u32)
    } else {
        format!("{fps:.2} FPS")
    }
}

fn section(title: &str) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, 8);
    section.set_valign(Align::Start);
    let label = Label::new(Some(&t(title).to_uppercase()));
    label.add_css_class("recording-editor-export-eyebrow");
    label.set_xalign(0.0);
    section.append(&label);
    section
}

fn segmented(options: &[(String, String)], active: usize) -> (GtkBox, Vec<ToggleButton>) {
    let track = GtkBox::new(Orientation::Horizontal, 4);
    track.add_css_class("recording-editor-export-segments");
    track.set_homogeneous(true);
    let mut buttons: Vec<ToggleButton> = Vec::with_capacity(options.len());
    for (index, (title, detail)) in options.iter().enumerate() {
        let button = ToggleButton::new();
        button.add_css_class("recording-editor-export-segment");
        if detail.is_empty() {
            button.set_label(title);
        } else {
            button.add_css_class("recording-editor-export-segment-tall");
            let lines = GtkBox::new(Orientation::Vertical, 1);
            lines.set_halign(Align::Center);
            lines.set_valign(Align::Center);
            let heading = Label::new(Some(title));
            heading.add_css_class("recording-editor-export-segment-title");
            let sub = Label::new(Some(detail));
            sub.add_css_class("recording-editor-export-segment-sub");
            lines.append(&heading);
            lines.append(&sub);
            button.set_child(Some(&lines));
            button.update_property(&[gtk4::accessible::Property::Label(&format!(
                "{title} {detail}"
            ))]);
        }
        if let Some(first) = buttons.first() {
            button.set_group(Some(first));
        }
        button.set_active(index == active);
        track.append(&button);
        buttons.push(button);
    }
    (track, buttons)
}

fn summary_row(summary: &GtkBox, label: &str) -> Label {
    let row = GtkBox::new(Orientation::Horizontal, 12);
    let name = Label::new(Some(label));
    name.add_css_class("recording-editor-export-summary-label");
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let value = Label::new(None);
    value.add_css_class("recording-editor-export-summary-value");
    value.set_xalign(1.0);
    value.set_wrap(true);
    value.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    value.set_justify(gtk4::Justification::Right);
    row.append(&name);
    row.append(&value);
    summary.append(&row);
    value
}

/// Whether an export `size` loses pixels against the composed `frame`.
fn shrinks(size: (u32, u32), frame: (u32, u32)) -> bool {
    size.0 < frame.0 || size.1 < frame.1
}

pub(in crate::recording::editor) fn estimate_bytes(
    state: &VideoEditState,
    settings: &ExportSettings,
) -> u64 {
    let (base_w, base_h) = state.output_dimensions();
    let size = settings.dimensions((base_w, base_h));
    let fps = settings
        .fps
        .map(f64::from)
        .unwrap_or_else(|| state.metadata.export_frame_rate().max(1.0));
    let seconds = state.content_end_seconds().max(0.0);
    let crf = settings.crf_or(state.quality.crf());
    let audio = if state.metadata.has_audio {
        export_rate::MP4_AUDIO_BPS
    } else {
        0.0
    };
    let (target, spread) = match (settings.effective_codec(), settings.hardware) {
        (Codec::Hevc, HardwarePreference::Auto) => (
            export_rate::hevc_estimate_bits_per_second(crf, size, fps),
            export_rate::BITRATE_SPREAD,
        ),
        (Codec::Hevc, _) => (
            export_rate::hevc_bits_per_second(crf, size, fps),
            export_rate::BITRATE_SPREAD,
        ),
        (_, HardwarePreference::Auto) => (
            export_rate::h264_bits_per_second(crf, size, fps),
            export_rate::BITRATE_SPREAD,
        ),
        _ => (
            export_rate::h264_bits_per_second(crf, size, fps),
            export_rate::H264_SPREAD,
        ),
    };
    let (_, typical, _) = export_rate::bytes(target, audio, seconds, spread);
    typical.round().max(0.0) as u64
}

#[derive(Debug, Clone, Copy)]
pub(in crate::recording::editor) struct CodecAvailability {
    pub(in crate::recording::editor) h264_software: bool,
    pub(in crate::recording::editor) h264_auto: bool,
    pub(in crate::recording::editor) hevc_software: bool,
    pub(in crate::recording::editor) hevc_auto: bool,
}

impl CodecAvailability {
    pub(in crate::recording::editor) fn allows(
        &self,
        codec: Codec,
        hardware: HardwarePreference,
    ) -> bool {
        match (codec, hardware) {
            (Codec::Hevc, HardwarePreference::Auto) => self.hevc_auto,
            (Codec::Hevc, _) => self.hevc_software,
            (_, HardwarePreference::Auto) => self.h264_auto,
            _ => self.h264_software,
        }
    }

    pub(in crate::recording::editor) fn any_hevc(&self) -> bool {
        self.hevc_software || self.hevc_auto
    }
}

pub(super) fn show(
    window: &ApplicationWindow,
    snapshot: VideoEditState,
    flow: export_flow::FlowSlot,
    then: Rc<dyn Fn(VideoEditState, ExportAction)>,
) -> GtkBox {
    use crate::capture::editor::window::icon_names::custom;
    let dark = crate::settings::windowing::prefers_dark_glass_theme();
    let icon_name = if dark {
        custom::VIDEO
    } else {
        custom::VIDEO_LIGHT
    };

    let card = GtkBox::new(Orientation::Vertical, 0);
    card.add_css_class("recording-editor-export-options-card");
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    let measured_width = window.width();
    let window_width = if measured_width > 0 {
        measured_width
    } else {
        window.default_width()
    };
    let target_width = if window_width > 0 {
        (window_width - ui_px(48.0)).clamp(ui_px(360.0), ui_px(580.0))
    } else {
        ui_px(580.0)
    };
    card.set_size_request(target_width, -1);

    let header = GtkBox::new(Orientation::Horizontal, 12);
    header.add_css_class("recording-editor-export-header");
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(ui_px(24.0));
    icon.set_valign(Align::Center);
    let title = Label::new(Some(&t("Export video")));
    title.add_css_class("recording-editor-export-dialog-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_valign(Align::Center);
    let close = Button::from_icon_name("window-close-symbolic");
    close.add_css_class("recording-editor-export-close");
    close.set_focusable(true);
    close.set_size_request(ui_px(30.0), ui_px(30.0));
    close.set_valign(Align::Center);
    close.set_tooltip_text(Some(&t("Close export options")));
    header.append(&icon);
    header.append(&title);
    header.append(&close);
    card.append(&header);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-export-scroll");
    scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroll.set_hexpand(true);
    scroll.set_propagate_natural_height(true);
    let measured_height = window.height();
    let window_height = if measured_height > 0 {
        measured_height
    } else {
        window.default_height()
    };
    let body_budget = if window_height > 0 {
        (window_height - ui_px(48.0) - ui_px(54.0) - ui_px(48.0) - ui_px(52.0)).max(ui_px(280.0))
    } else {
        560
    };
    scroll.set_max_content_height(body_budget);
    let content = GtkBox::new(Orientation::Vertical, 20);
    scroll.set_child(Some(&content));
    card.append(&scroll);

    let frame_size = snapshot.output_dimensions();
    let original_edge = frame_size.0.min(frame_size.1);
    let source_fps = snapshot.metadata.export_frame_rate();

    let resolution_options: Vec<(String, String)> = RESOLUTION_CHOICES
        .iter()
        .map(|edge| match edge {
            None => (t("Original"), format!("{original_edge}p")),
            Some(720) => ("HD".to_string(), "720p".to_string()),
            Some(1080) => ("FHD".to_string(), "1080p".to_string()),
            _ => ("4K".to_string(), "2160p".to_string()),
        })
        .collect();
    let resolution_choice = Rc::new(Cell::new(0usize));
    let (resolution_track, resolution_buttons) = segmented(&resolution_options, 0);
    for (index, button) in resolution_buttons.iter().enumerate() {
        let choice = resolution_choice.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                choice.set(index);
            }
        });
    }
    let resolution_section = section("Resolution");
    resolution_section.append(&resolution_track);
    let downscale_note = Label::new(Some(&t(
        "Smaller than the original, so fine text will look softer.",
    )));
    downscale_note.add_css_class("recording-editor-export-muted");
    downscale_note.set_xalign(0.0);
    downscale_note.set_wrap(true);
    downscale_note.set_visible(false);
    resolution_section.append(&downscale_note);
    content.append(&resolution_section);

    let fps_choice = Rc::new(Cell::new(0usize));
    let fps_options: Vec<(String, String)> = FPS_CHOICES
        .iter()
        .map(|rate| {
            (
                rate.map_or_else(|| t("Original"), |fps| fps.to_string()),
                String::new(),
            )
        })
        .collect();
    let (fps_track, fps_buttons) = segmented(&fps_options, 0);
    fps_buttons[0].set_tooltip_text(Some(&fps_text(source_fps)));
    for (index, button) in fps_buttons.iter().enumerate() {
        let choice = fps_choice.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                choice.set(index);
            }
        });
    }
    let fps_section = section("Frame rate");
    fps_section.set_hexpand(true);
    fps_section.append(&fps_track);

    let codec_choice = Rc::new(Cell::new(Codec::H264));
    let codec_options = [
        ("H.264".to_string(), String::new()),
        ("HEVC".to_string(), String::new()),
    ];
    let (codec_track, codec_buttons) = segmented(&codec_options, 0);
    for (index, button) in codec_buttons.iter().enumerate() {
        let codec_choice = codec_choice.clone();
        let codec = if index == 1 { Codec::Hevc } else { Codec::H264 };
        button.connect_toggled(move |button| {
            if button.is_active() {
                codec_choice.set(codec);
            }
        });
    }
    let hevc_button = codec_buttons[1].clone();
    hevc_button.set_sensitive(false);
    let checking = t("Checking encoder support…");
    hevc_button.set_tooltip_text(Some(&checking));
    let codec_section = section("Codec");
    codec_section.append(&codec_track);
    let pickers_row = GtkBox::new(Orientation::Horizontal, 16);
    pickers_row.append(&fps_section);
    pickers_row.append(&codec_section);
    let codec_note = Label::new(Some(&t(
        "Smaller files at the same quality, but not every app or browser plays HEVC.",
    )));
    codec_note.add_css_class("recording-editor-export-muted");
    codec_note.set_xalign(0.0);
    codec_note.set_wrap(true);
    codec_note.set_visible(false);
    let pickers = GtkBox::new(Orientation::Vertical, 8);
    pickers.append(&pickers_row);
    pickers.append(&codec_note);
    content.append(&pickers);

    let quality_choice = Rc::new(Cell::new(nearest_quality_index(snapshot.quality.crf())));
    let quality_options: Vec<(String, String)> = QUALITY_CHOICES
        .iter()
        .map(|(_, name, _)| (t(name), String::new()))
        .collect();
    let (quality_track, quality_buttons) = segmented(&quality_options, quality_choice.get());
    for (index, button) in quality_buttons.iter().enumerate() {
        let choice = quality_choice.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                choice.set(index);
            }
        });
    }
    let description = Label::new(None);
    description.add_css_class("recording-editor-export-muted");
    description.set_xalign(0.0);
    description.set_wrap(true);
    description.set_max_width_chars(70);
    let quality_section = section("Quality");
    quality_section.append(&quality_track);
    quality_section.append(&description);
    content.append(&quality_section);

    let hardware_choice = Rc::new(Cell::new(false));
    let hardware_card = GtkBox::new(Orientation::Horizontal, 14);
    hardware_card.add_css_class("recording-editor-export-toggle-card");
    let hardware_note_text =
        t("Use the GPU encoder when one is available. Falls back to the CPU automatically.");
    hardware_card.set_tooltip_text(Some(&hardware_note_text));
    let hardware_text = GtkBox::new(Orientation::Vertical, 3);
    hardware_text.set_hexpand(true);
    hardware_text.set_valign(Align::Center);
    let hardware_title = Label::new(Some(&t("Hardware acceleration")));
    hardware_title.add_css_class("recording-editor-export-toggle-title");
    hardware_title.set_xalign(0.0);
    let hardware_note = Label::new(Some(&hardware_note_text));
    hardware_note.add_css_class("recording-editor-export-muted");
    hardware_note.set_xalign(0.0);
    hardware_note.set_wrap(true);
    hardware_text.append(&hardware_title);
    hardware_text.append(&hardware_note);
    let hardware_switch = super::tool_sidebar::sidebar_toggle(&t("Hardware acceleration"));
    hardware_switch.add_css_class("recording-editor-export-switch");
    hardware_switch.set_active(false);
    hardware_switch.connect_toggled({
        let hardware_choice = hardware_choice.clone();
        move |toggle| {
            hardware_choice.set(toggle.is_active());
        }
    });
    hardware_card.append(&hardware_text);
    hardware_card.append(&hardware_switch);
    content.append(&hardware_card);

    let summary = GtkBox::new(Orientation::Vertical, 8);
    summary.add_css_class("recording-editor-export-summary");
    let output_value = summary_row(&summary, &t("Output"));
    let format_value = summary_row(&summary, &t("Format"));
    let size_value = summary_row(&summary, &t("Estimated size"));
    let time_value = summary_row(&summary, &t("Export time"));
    content.append(&summary);

    let availability_note = Label::new(None);
    availability_note.add_css_class("recording-editor-export-muted");
    availability_note.add_css_class("recording-editor-export-availability");
    availability_note.set_xalign(0.0);
    availability_note.set_wrap(true);
    availability_note.set_visible(false);

    let actions = GtkBox::new(Orientation::Horizontal, 16);
    actions.add_css_class("recording-editor-export-actions");
    let copy = Button::with_label(&t("Copy to clipboard"));
    copy.add_css_class("recording-editor-export-action");
    copy.set_width_request(ui_px(170.0));
    copy.set_tooltip_text(Some(&t(
        "Export a file and copy it to the clipboard for pasting into other apps.",
    )));
    copy.set_sensitive(false);
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let export = Button::with_label(&t("Export to file"));
    export.add_css_class("recording-editor-export-action");
    export.add_css_class("recording-editor-export-primary");
    export.set_width_request(ui_px(170.0));
    export.set_sensitive(false);
    actions.append(&copy);
    actions.append(&spacer);
    actions.append(&export);
    // The note explains why the actions are disabled, so it has to sit outside
    // the scrolled body and stay visible above the buttons.
    card.append(&availability_note);
    card.append(&actions);

    let availability = Rc::new(Cell::new(None::<CodecAvailability>));

    let current_settings = {
        let resolution_choice = resolution_choice.clone();
        let fps_choice = fps_choice.clone();
        let codec_choice = codec_choice.clone();
        let quality_choice = quality_choice.clone();
        let hardware_choice = hardware_choice.clone();
        let initial = quality_choice.get();
        Rc::new(move || ExportSettings {
            resolution: RESOLUTION_CHOICES[resolution_choice.get()],
            fps: FPS_CHOICES[fps_choice.get()],
            codec: codec_choice.get(),
            crf: selected_crf(initial, quality_choice.get()),
            hardware: if hardware_choice.get() {
                HardwarePreference::Auto
            } else {
                HardwarePreference::Software
            },
        })
    };

    let update_summary = {
        let snapshot = snapshot.clone();
        let current_settings = current_settings.clone();
        let quality_choice = quality_choice.clone();
        let availability = availability.clone();
        let codec_note = codec_note.clone();
        let downscale_note = downscale_note.clone();
        let output_value = output_value.clone();
        let format_value = format_value.clone();
        let size_value = size_value.clone();
        let time_value = time_value.clone();
        let description = description.clone();
        let availability_note = availability_note.clone();
        let export_button = export.clone();
        let copy_button = copy.clone();
        let hevc_button = hevc_button.clone();
        move || {
            let settings = current_settings().sanitized();
            let (w, h) = settings.dimensions(frame_size);
            let fps = settings.fps.map_or(source_fps, f64::from);
            downscale_note.set_visible(shrinks((w, h), frame_size));
            output_value.set_text(&format!("{w} × {h} · {}", fps_text(fps)));
            let hevc = settings.effective_codec() == Codec::Hevc;
            format_value.set_text(if hevc { "MP4 · HEVC" } else { "MP4 · H.264" });
            codec_note.set_visible(hevc);
            size_value.set_text(&format!(
                "≈ {}",
                format_size(estimate_bytes(&snapshot, &settings))
            ));
            let hardware = settings.hardware == HardwarePreference::Auto;
            let seconds = snapshot.content_end_seconds().max(0.0);
            let estimate = export_rate::export_seconds((w, h), fps, seconds)
                * if hardware { 0.35 } else { 1.0 };
            time_value.set_text(&format!("≈ {}", export_rate::format_duration(estimate)));
            let quality_index = quality_choice.get();
            let (_, _, quality_description) = QUALITY_CHOICES[quality_index];
            description.set_text(&t(quality_description));

            let allows = availability
                .get()
                .map(|state| state.allows(settings.effective_codec(), settings.hardware));
            match allows {
                None => {
                    availability_note.set_visible(false);
                    hevc_button.set_sensitive(false);
                    export_button.set_sensitive(!hevc);
                    copy_button.set_sensitive(!hevc);
                }
                Some(true) => {
                    availability_note.set_visible(false);
                    let any_hevc = availability.get().is_some_and(|state| state.any_hevc());
                    hevc_button.set_sensitive(any_hevc);
                    if any_hevc {
                        let ok = t("Encode with HEVC");
                        hevc_button.set_tooltip_text(Some(&ok));
                    } else {
                        let unavail = t("This ffmpeg build has no HEVC encoder");
                        hevc_button.set_tooltip_text(Some(&unavail));
                    }
                    export_button.set_sensitive(true);
                    copy_button.set_sensitive(true);
                }
                Some(false) => {
                    let message = t("The selected codec cannot encode on this machine");
                    availability_note.set_text(&message);
                    availability_note.set_visible(true);
                    export_button.set_sensitive(false);
                    copy_button.set_sensitive(false);
                }
            }
        }
    };
    for button in resolution_buttons
        .iter()
        .chain(fps_buttons.iter())
        .chain(codec_buttons.iter())
        .chain(quality_buttons.iter())
    {
        button.connect_toggled({
            let update_summary = update_summary.clone();
            move |_| update_summary()
        });
    }
    hardware_switch.connect_toggled({
        let update_summary = update_summary.clone();
        move |_| update_summary()
    });

    let (availability_sender, availability_receiver) =
        std::sync::mpsc::channel::<CodecAvailability>();
    std::thread::spawn(move || {
        let result = CodecAvailability {
            h264_software: hardware_encode::codec_export_available(
                Codec::H264,
                HardwarePreference::Software,
            ),
            h264_auto: hardware_encode::codec_export_available(
                Codec::H264,
                HardwarePreference::Auto,
            ),
            hevc_software: hardware_encode::codec_export_available(
                Codec::Hevc,
                HardwarePreference::Software,
            ),
            hevc_auto: hardware_encode::codec_export_available(
                Codec::Hevc,
                HardwarePreference::Auto,
            ),
        };
        let _ = availability_sender.send(result);
    });
    glib::timeout_add_local(std::time::Duration::from_millis(120), {
        let availability = availability.clone();
        let update_summary = update_summary.clone();
        let card = card.clone();
        move || match availability_receiver.try_recv() {
            Ok(result) => {
                availability.set(Some(result));
                update_summary();
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if card.parent().is_none() {
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                update_summary();
                glib::ControlFlow::Break
            }
        }
    });
    update_summary();

    let busy = Rc::new(Cell::new(false));
    let action_taken = Rc::new(Cell::new(false));

    let Some(overlay) = window
        .child()
        .and_then(|child| child.downcast::<gtk4::Overlay>().ok())
    else {
        export_flow::release(&flow);
        return card;
    };
    dialogs::set_editor_modal_blur(window, true);
    let card = crate::modal_clip::clip(&card, f64::from(ui_px(22.0)));
    overlay.add_overlay(&card);

    let dismiss = {
        let card = card.downgrade();
        let overlay = overlay.downgrade();
        let window = window.downgrade();
        Rc::new(move || {
            if let (Some(overlay), Some(card)) = (overlay.upgrade(), card.upgrade()) {
                overlay.remove_overlay(&card);
            }
            if let Some(window) = window.upgrade() {
                dialogs::set_editor_modal_blur(&window, false);
            }
        })
    };

    let run = {
        let busy = busy.clone();
        let action_taken = action_taken.clone();
        let dismiss = dismiss.clone();
        let then = then.clone();
        let snapshot = snapshot.clone();
        move |action: ExportAction| {
            if busy.replace(true) {
                return;
            }
            action_taken.set(true);
            let mut export_state = snapshot.clone();
            export_state.export_settings = current_settings().sanitized();
            dismiss();
            then(export_state, action);
        }
    };
    export.connect_clicked({
        let run = run.clone();
        move |_| run(ExportAction::SaveToFile)
    });
    copy.connect_clicked({
        let run = run.clone();
        move |_| run(ExportAction::CopyToClipboard)
    });
    close.connect_clicked({
        let dismiss = dismiss.clone();
        move |_| dismiss()
    });
    card.connect_parent_notify({
        let action_taken = action_taken.clone();
        let flow = flow.clone();
        let window = window.downgrade();
        move |card| {
            if card.parent().is_some() {
                return;
            }
            if let Some(window) = window.upgrade() {
                dialogs::set_editor_modal_blur(&window, false);
            }
            if !action_taken.get() {
                export_flow::release(&flow);
            }
        }
    });
    let keys = EventControllerKey::new();
    keys.connect_key_pressed({
        let dismiss = dismiss.clone();
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dismiss();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    card.add_controller(keys);
    card.set_visible(true);
    if !export.grab_focus() {
        close.grab_focus();
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_smaller_export_warns_about_softer_text() {
        let size = |edge| {
            ExportSettings {
                resolution: edge,
                ..ExportSettings::default()
            }
            .dimensions((1920, 1200))
        };
        assert!(shrinks(size(Some(1080)), (1920, 1200)));
        assert!(shrinks(size(Some(720)), (1920, 1200)));
        assert!(!shrinks(size(None), (1920, 1200)));
        assert!(!shrinks(size(Some(2160)), (1920, 1200)));
    }

    #[test]
    fn the_nearest_quality_tier_tracks_the_project_crf() {
        assert_eq!(nearest_quality_index(14), 0);
        assert_eq!(nearest_quality_index(16), 0);
        assert_eq!(nearest_quality_index(24), 1);
        assert_eq!(nearest_quality_index(20), 1);
        assert_eq!(nearest_quality_index(30), 2);
        assert_eq!(nearest_quality_index(51), 3);
        assert_eq!(QUALITY_CHOICES.len(), 4);
    }

    #[test]
    fn the_initial_tier_forwards_the_project_crf_until_changed() {
        let initial = nearest_quality_index(24);
        assert_eq!(selected_crf(initial, initial), None);
        assert_eq!(selected_crf(initial, 0), Some(14));
        assert_eq!(selected_crf(initial, 3), Some(42));
    }

    #[test]
    fn each_segmented_track_offers_four_choices() {
        assert_eq!(RESOLUTION_CHOICES.len(), 4);
        assert_eq!(FPS_CHOICES.len(), 4);
        assert_eq!(QUALITY_CHOICES.len(), 4);
        let Some(count) = crate::test_support::with_gtk(|| {
            segmented(
                &[
                    ("A".to_string(), String::new()),
                    ("B".to_string(), String::new()),
                    ("C".to_string(), String::new()),
                    ("D".to_string(), String::new()),
                ],
                0,
            )
            .1
            .len()
        }) else {
            return;
        };
        assert_eq!(count, 4);
    }

    #[test]
    fn codec_availability_respects_the_requested_policy() {
        let all = CodecAvailability {
            h264_software: true,
            h264_auto: true,
            hevc_software: false,
            hevc_auto: true,
        };
        assert!(all.allows(Codec::H264, HardwarePreference::Software));
        assert!(!all.allows(Codec::Hevc, HardwarePreference::Software));
        assert!(all.allows(Codec::Hevc, HardwarePreference::Auto));
        assert!(!all.allows(Codec::Hevc, HardwarePreference::Environment));
    }
}
