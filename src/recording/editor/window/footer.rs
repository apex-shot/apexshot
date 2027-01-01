use super::dialogs;
use super::export_flow;
use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use crate::recording::editor::ffmpeg;
use crate::recording::editor::model::VideoEditState;
use gtk4::{
    gio, glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, DrawingArea,
    FileChooserAction, FileChooserNative, FileFilter, Image, Label, Orientation, ResponseType,
    Spinner,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::i18n::{t, tfmt};

pub(super) fn build_inspector_actions(
    window: &ApplicationWindow,
    state: Arc<Mutex<VideoEditState>>,
    exporting: Rc<Cell<bool>>,
    export_cancellation: Arc<AtomicBool>,
    export_flow_active: export_flow::FlowActive,
) -> GtkBox {
    let footer = GtkBox::new(Orientation::Horizontal, 6);
    footer.add_css_class("recording-editor-footer");
    footer.add_css_class("recording-editor-inspector-toolbar");
    footer.add_css_class("editor-sidebar-actions");
    footer.set_hexpand(true);

    let copy = icon_action_button(
        crate::capture::editor::window::icon_names::custom::COPY_SYMBOLIC,
        &t("Copy the recording path to the clipboard"),
    );
    let upload = icon_action_button(
        crate::capture::editor::window::icon_names::custom::CLOUD_OUTLINE_THIN_SYMBOLIC,
        &t("Export with your current settings, then upload"),
    );
    let done = Button::with_label(&t("Done"));
    done.set_has_frame(false);
    done.add_css_class("recording-editor-primary-button");
    done.set_halign(Align::End);
    done.set_tooltip_text(Some(&t("Export the edited MP4")));
    let spinner = Spinner::new();
    spinner.set_visible(false);

    let export_controls = vec![
        copy.clone().upcast::<gtk4::Widget>(),
        upload.clone().upcast::<gtk4::Widget>(),
        done.clone().upcast::<gtk4::Widget>(),
    ];

    copy.connect_clicked({
        let state = state.clone();
        move |_| {
            let path = state.lock().unwrap().metadata.path.clone();
            if let Err(err) = crate::utils::clipboard::copy_uri_to_clipboard(&path) {
                crate::utils::notify::desktop_notification(&t("Copy failed"), &err.to_string());
            } else {
                crate::utils::notify::desktop_notification(
                    &t("Copied"),
                    &t("Recording path copied"),
                );
            }
        }
    });

    wire_upload_button(
        &upload,
        window,
        state.clone(),
        export_controls.clone(),
        spinner.clone(),
        exporting.clone(),
        export_cancellation.clone(),
        export_flow_active.clone(),
    );
    wire_export_button(
        &done,
        window,
        state,
        export_controls,
        spinner.clone(),
        exporting,
        export_cancellation,
        export_flow_active,
    );

    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&copy);
    footer.append(&upload);
    footer.append(&spinner);
    footer.append(&spacer);
    footer.append(&done);
    footer
}

fn icon_action_button(icon_name: &str, tooltip: &str) -> Button {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("recording-editor-inspector-icon");
    button.set_tooltip_text(Some(tooltip));
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(ui_px(16.0));
    button.set_child(Some(&icon));
    button
}

/// Paint the same export arrow and upgrade disc the image editor's Export
/// button uses.
fn export_action_icon(upgrade: bool) -> DrawingArea {
    let icon = DrawingArea::new();
    icon.set_content_width(ui_px(16.0));
    icon.set_content_height(ui_px(16.0));
    icon.set_valign(Align::Center);
    icon.set_draw_func(move |area, cr, width, height| {
        cr.scale(f64::from(width) / 16.0, f64::from(height) / 16.0);
        let color = area.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        cr.set_line_width(ui_px_f(1.35));
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        cr.set_line_join(gtk4::cairo::LineJoin::Round);
        if upgrade {
            // Cut the arrow out of the disc so the gradient shows through.
            cr.push_group();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.arc(8.0, 8.0, 7.5, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_operator(gtk4::cairo::Operator::Clear);
            cr.move_to(8.0, 11.5);
            cr.line_to(8.0, 4.5);
            cr.move_to(4.9, 7.6);
            cr.line_to(8.0, 4.5);
            cr.line_to(11.1, 7.6);
            let _ = cr.stroke();
            let _ = cr.pop_group_to_source();
            let _ = cr.paint();
            return;
        }
        cr.move_to(5.0, 4.0);
        cr.line_to(8.0, 1.0);
        cr.line_to(11.0, 4.0);
        cr.move_to(8.0, 1.0);
        cr.line_to(8.0, 10.0);
        cr.move_to(4.5, 6.0);
        cr.line_to(3.5, 6.0);
        cr.curve_to(2.0, 6.0, 2.0, 7.0, 2.0, 8.0);
        cr.line_to(2.0, 13.0);
        cr.curve_to(2.0, 14.0, 2.5, 15.0, 4.0, 15.0);
        cr.line_to(12.0, 15.0);
        cr.curve_to(13.5, 15.0, 14.0, 14.0, 14.0, 13.0);
        cr.line_to(14.0, 8.0);
        cr.curve_to(14.0, 7.0, 14.0, 6.0, 12.5, 6.0);
        cr.line_to(11.5, 6.0);
        let _ = cr.stroke();
    });
    icon
}

fn set_export_button_face(button: &Button, face: &str) {
    let upgrade = button.has_css_class("recording-editor-export-upgrade");
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.set_halign(Align::Center);
    row.set_valign(Align::Center);
    row.append(&export_action_icon(upgrade));
    let label = Label::new(Some(face));
    label.set_valign(Align::Center);
    row.append(&label);
    button.set_child(Some(&row));
}

/// Only a Studio export that exhausted its trial should offer an upgrade.
/// The click handler still runs the normal export gate, including its retry.
pub(super) fn sync_export_face(button: &Button, access: &crate::studio_entitlement::StudioAccess) {
    use crate::studio_entitlement::{StudioAccess, StudioEntitlementError};
    // Busy and success faces own their child until export completes.
    if !button.is_sensitive() || button.has_css_class("editor-button-success") {
        return;
    }
    let upgrade = matches!(
        access,
        StudioAccess::Blocked(StudioEntitlementError::NotActivated)
    );
    if button.has_css_class("recording-editor-export-upgrade") == upgrade {
        return;
    }
    if upgrade {
        button.add_css_class("recording-editor-export-upgrade");
        set_export_button_face(button, &t("Upgrade"));
    } else {
        button.remove_css_class("recording-editor-export-upgrade");
        set_export_button_face(button, &t("Export"));
    }
}

fn export_button_label(button: &Button) -> String {
    button
        .child()
        .and_then(|child| child.downcast::<GtkBox>().ok())
        .and_then(|row| row.last_child())
        .and_then(|child| child.downcast::<Label>().ok())
        .map(|label| label.text().to_string())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| t("Export").into())
}

fn set_export_button_label(button: &Button, text: &str) {
    if let Some(label) = button
        .child()
        .and_then(|child| child.downcast::<GtkBox>().ok())
        .and_then(|row| row.last_child())
        .and_then(|child| child.downcast::<Label>().ok())
    {
        if label.text() != text {
            label.set_text(text);
        }
    } else {
        button.set_label(text);
    }
}

pub(super) fn build_export_action(
    window: &ApplicationWindow,
    state: Arc<Mutex<VideoEditState>>,
    exporting: Rc<Cell<bool>>,
    export_cancellation: Arc<AtomicBool>,
    export_flow_active: export_flow::FlowActive,
) -> (Button, Spinner) {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("recording-editor-primary-button");
    button.add_css_class("recording-editor-title-export");
    button.set_tooltip_text(Some(&t("Export the edited MP4")));
    button.set_valign(Align::Center);
    set_export_button_face(&button, &t("Export"));

    let spinner = Spinner::new();
    spinner.set_size_request(ui_px(12.0), ui_px(12.0));
    spinner.set_visible(false);
    spinner.set_valign(Align::Center);

    wire_export_button(
        &button,
        window,
        state,
        vec![
            button.clone().upcast::<gtk4::Widget>(),
            spinner.clone().upcast(),
        ],
        spinner.clone(),
        exporting,
        export_cancellation,
        export_flow_active,
    );

    (button, spinner)
}

fn wire_upload_button(
    button: &Button,
    window: &ApplicationWindow,
    state: Arc<Mutex<VideoEditState>>,
    controls: Vec<gtk4::Widget>,
    spinner: Spinner,
    exporting: Rc<Cell<bool>>,
    export_cancellation: Arc<AtomicBool>,
    export_flow_active: export_flow::FlowActive,
) {
    button.set_sensitive(state.lock().unwrap().has_source_video());
    let window = window.downgrade();
    button.connect_clicked(move |button| {
        if exporting.get() || export_flow_active.get() || !state.lock().unwrap().has_source_video()
        {
            return;
        }

        let state_snapshot = state.lock().unwrap().clone();
        let Some(gate_window) = window.upgrade() else {
            return;
        };
        let retry = button.clone();
        if !crate::studio_upsell::gate(
            &gate_window,
            crate::studio_entitlement::capabilities_for_video(&state_snapshot),
            move || retry.emit_clicked(),
        ) {
            return;
        }
        let was_trial = crate::studio_entitlement::studio_access(
            crate::studio_entitlement::capabilities_for_video(&state_snapshot),
        )
        .is_trial();

        let config = crate::config::load_config();
        if crate::cloud::sign_in::needs_apexshot_sign_in(&config) {
            let retry = button.downgrade();
            crate::cloud::sign_in::prompt_for_upload(
                Some(gate_window.upcast_ref::<gtk4::Window>()),
                move || {
                    if let Some(button) = retry.upgrade() {
                        button.emit_clicked();
                    }
                },
            );
            return;
        }
        if !crate::cloud::upload::is_configured(&config) {
            let (title, body) = crate::cloud::upload::not_configured_notification(&config);
            crate::utils::notify::desktop_notification(&title, &body);
            return;
        }

        exporting.set(true);
        export_cancellation.store(false, Ordering::Release);
        spinner.set_visible(true);
        spinner.start();
        for control in &controls {
            control.set_sensitive(false);
        }

        // Export with current editor settings first, then upload the result.
        let cancellation_worker = export_cancellation.clone();
        let (sender, receiver) = std::sync::mpsc::channel::<(
            Result<String, crate::cloud::upload::UploadError>,
            bool,
            Option<crate::cloud::limit_prompt::UploadHeadsUp>,
        )>();
        std::thread::spawn(move || {
            let mut rendered = false;
            let result = (|| {
                if cancellation_worker.load(Ordering::Acquire) {
                    return Err(crate::cloud::upload::UploadError::Server(
                        "Export cancelled".into(),
                    ));
                }
                crate::studio_entitlement::ensure_export_allowed(
                    crate::studio_entitlement::capabilities_for_video(&state_snapshot),
                )
                .map_err(|error| {
                    crate::cloud::upload::UploadError::Server(format!(
                        "Export before upload failed: {error}"
                    ))
                })?;
                // Reuse the last export while every input that shaped it is
                // unchanged, so uploading costs no second encode.
                let cached_path = crate::recording::editor::export_cache::find(
                    &state_snapshot,
                    Some(&cancellation_worker),
                );
                if cancellation_worker.load(Ordering::Acquire) {
                    return Err(crate::cloud::upload::UploadError::Server(
                        "Export cancelled".into(),
                    ));
                }
                let path = if let Some(path) = cached_path {
                    path
                } else {
                    rendered = true;
                    ffmpeg::export_edited_to_cancellable(
                        &state_snapshot,
                        state_snapshot.export_path(),
                        Some(&cancellation_worker),
                    )
                    .map_err(|err| {
                        crate::cloud::upload::UploadError::Server(format!(
                            "Export before upload failed: {err}"
                        ))
                    })?
                };
                if cancellation_worker.load(Ordering::Acquire) {
                    return Err(crate::cloud::upload::UploadError::Server(
                        "Export cancelled".into(),
                    ));
                }
                crate::cloud::upload::upload_file(&config, &path).map(|result| result.share_url)
            })();
            let heads_up = if result.is_ok() {
                crate::cloud::limit_prompt::usage_heads_up(&config)
            } else {
                None
            };
            let _ = sender.send((result, rendered, heads_up));
        });

        let controls = controls.clone();
        let spinner = spinner.clone();
        let exporting = exporting.clone();
        let window = window.clone();
        let export_cancellation = export_cancellation.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            match receiver.try_recv() {
                Ok((result, rendered, heads_up)) => {
                    exporting.set(false);
                    spinner.stop();
                    spinner.set_visible(false);
                    for control in &controls {
                        control.set_sensitive(true);
                    }
                    if export_cancellation.load(Ordering::Acquire) {
                        return glib::ControlFlow::Break;
                    }
                    match result {
                        Ok(share_url) => match window.upgrade() {
                            Some(window) => {
                                let copied_now =
                                    crate::utils::clipboard::copy_text_when_window_active(
                                        window.upcast_ref(),
                                        &share_url,
                                    );
                                let mut body = if copied_now {
                                    t("Share link copied to clipboard")
                                } else {
                                    t("Switch back to the editor to copy the link")
                                };
                                // A fresh export inside this upload already
                                // consumed one finished Studio output; a cached
                                // export was consumed when it was first written.
                                // The floating toast carries the trial count,
                                // so the notification only keeps it as a
                                // fallback when no overlay could host the card.
                                if rendered {
                                    let shown = was_trial
                                        && crate::studio_trial_toast::show(
                                            &window,
                                            crate::studio_trial::trial_remaining(),
                                        );
                                    if !shown {
                                        if let Some(text) =
                                            crate::studio_trial::finished_feedback(was_trial)
                                        {
                                            body = format!("{body}\n\n{text}");
                                        }
                                    }
                                }
                                if let Some(heads_up) = &heads_up {
                                    body = heads_up.append_to(&body);
                                }
                                crate::utils::notify::desktop_notification(
                                    &t("Upload complete"),
                                    &body,
                                );
                                if let Some(heads_up) = &heads_up {
                                    for limit in &heads_up.cards {
                                        crate::cloud::upgrade::show_prompt_almost(&window, limit);
                                    }
                                }
                            }
                            None => {
                                let mut body = tfmt("Share link: {url}", &[("url", &share_url)]);
                                if let Some(heads_up) = &heads_up {
                                    body = heads_up.append_to(&body);
                                }
                                crate::utils::notify::desktop_notification(
                                    &t("Upload complete"),
                                    &body,
                                );
                            }
                        },
                        Err(err) => {
                            if let crate::cloud::upload::UploadError::UpgradeRequired(limit) = &err
                            {
                                if let Some(window) = window.upgrade() {
                                    crate::cloud::upgrade::show_prompt(&window, limit);
                                }
                            } else {
                                crate::utils::notify::desktop_notification(
                                    &t("Upload failed"),
                                    &err.to_string(),
                                );
                            }
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    exporting.set(false);
                    spinner.stop();
                    spinner.set_visible(false);
                    for control in &controls {
                        control.set_sensitive(true);
                    }
                    crate::utils::notify::desktop_notification(
                        &t("Upload failed"),
                        &t("ApexShot lost contact with the upload worker."),
                    );
                    glib::ControlFlow::Break
                }
            }
        });
    });
}

pub(in crate::recording::editor) fn reserve_copy_export_path(
    state: &VideoEditState,
) -> Option<PathBuf> {
    let suggested = state.export_path();
    let dir = crate::config::load_config()
        .video_editor_export_dir(suggested.parent().unwrap_or_else(|| Path::new("")));
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!(
            "could not create the export folder {}: {err}",
            dir.display()
        );
        return None;
    }
    let stem = suggested
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".to_string());
    reserve_in_dir(&dir, &stem)
}

fn reserve_in_dir(dir: &Path, stem: &str) -> Option<PathBuf> {
    for index in 0..1000u32 {
        let name = if index == 0 {
            format!("{stem}.mp4")
        } else {
            format!("{stem}-{index}.mp4")
        };
        let candidate = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                drop(file);
                return Some(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                eprintln!("could not reserve {}: {err}", candidate.display());
                return None;
            }
        }
    }
    eprintln!("no free export name left under {}", dir.display());
    None
}

fn wire_export_button(
    button: &Button,
    window: &ApplicationWindow,
    state: Arc<Mutex<VideoEditState>>,
    controls: Vec<gtk4::Widget>,
    spinner: Spinner,
    exporting: Rc<Cell<bool>>,
    export_cancellation: Arc<AtomicBool>,
    export_flow_active: export_flow::FlowActive,
) {
    let window = window.clone();
    let chooser_slot_click = Rc::new(RefCell::new(None::<FileChooserNative>));
    button.set_sensitive(state.lock().unwrap().has_source_video());
    button.connect_clicked(move |button| {
        if exporting.get()
            || export_flow_active.get()
            || chooser_slot_click.borrow().is_some()
            || !state.lock().unwrap().has_source_video()
        {
            return;
        }
        let state_snapshot = state.lock().unwrap().clone();
        if state_snapshot.redact.scan.is_some() || state_snapshot.redact.scan_targets.is_some() {
            return;
        }
        let retry = button.clone();
        if !crate::studio_upsell::gate(
            &window,
            crate::studio_entitlement::capabilities_for_video(&state_snapshot),
            move || retry.emit_clicked(),
        ) {
            return;
        }

        let Some(flow) = export_flow::ActiveFlow::begin(&window, &export_flow_active) else {
            return;
        };
        export_cancellation.store(false, Ordering::Release);

        let state_actions = state.clone();
        let window_actions = window.clone();
        let controls_actions = controls.clone();
        let spinner_actions = spinner.clone();
        let exporting_actions = exporting.clone();
        let export_cancellation_actions = export_cancellation.clone();
        let chooser_slot_actions = chooser_slot_click.clone();
        let export_button_actions = button.clone();
        super::export_options::show(
            &window,
            state_snapshot,
            flow.clone(),
            Rc::new(move |export_state, action| match action {
                super::export_options::ExportAction::CopyToClipboard => {
                    let Some(path) = reserve_copy_export_path(&export_state) else {
                        export_flow::release(&flow);
                        dialogs::show_error(
                            &window_actions,
                            &t("Export failed"),
                            &t("ApexShot could not reserve a file for the export."),
                            None,
                        );
                        return;
                    };
                    start_card_export(
                        &window_actions,
                        &state_actions,
                        export_state,
                        path,
                        true,
                        flow.clone(),
                        &controls_actions,
                        &spinner_actions,
                        &exporting_actions,
                        &export_button_actions,
                        &export_cancellation_actions,
                    );
                }
                super::export_options::ExportAction::SaveToFile => {
                    choose_export_path(
                        &window_actions,
                        &state_actions,
                        export_state,
                        flow.clone(),
                        &controls_actions,
                        &spinner_actions,
                        &exporting_actions,
                        &export_button_actions,
                        &export_cancellation_actions,
                        &chooser_slot_actions,
                    );
                }
            }),
        );
    });
}

fn start_card_export(
    window: &ApplicationWindow,
    state: &Arc<Mutex<VideoEditState>>,
    export_state: VideoEditState,
    path: PathBuf,
    copy_to_clipboard: bool,
    flow: export_flow::FlowSlot,
    controls: &[gtk4::Widget],
    spinner: &Spinner,
    exporting: &Rc<Cell<bool>>,
    export_button: &Button,
    export_cancellation: &Arc<AtomicBool>,
) {
    state.lock().unwrap().export_settings = export_state.export_settings;
    let idle_label = export_button_label(export_button);
    exporting.set(true);
    set_export_button_label(export_button, &t("Exporting…"));
    spinner.set_visible(true);
    spinner.start();
    for control in controls {
        control.set_sensitive(false);
    }

    let controls = controls.to_vec();
    let spinner = spinner.clone();
    let exporting = exporting.clone();
    let export_button = export_button.clone();
    let restore = Rc::new(move || {
        set_export_button_label(&export_button, &idle_label);
        spinner.stop();
        spinner.set_visible(false);
        for control in &controls {
            control.set_sensitive(true);
        }
    });

    super::export_card::start(
        window,
        export_state,
        path,
        copy_to_clipboard,
        flow,
        restore,
        exporting.clone(),
        export_cancellation.clone(),
    );
}

fn choose_export_path(
    window: &ApplicationWindow,
    state: &Arc<Mutex<VideoEditState>>,
    export_state: VideoEditState,
    flow: export_flow::FlowSlot,
    controls: &[gtk4::Widget],
    spinner: &Spinner,
    exporting: &Rc<Cell<bool>>,
    export_button: &Button,
    export_cancellation: &Arc<AtomicBool>,
    chooser_slot: &Rc<RefCell<Option<FileChooserNative>>>,
) {
    let suggested = export_state.export_path();
    let suggested_dir = crate::config::load_config()
        .video_editor_export_dir(suggested.parent().unwrap_or_else(|| Path::new("")));
    let title = t("Export video");
    let export = t("Export");
    let cancel = t("Cancel");
    let chooser = FileChooserNative::new(
        Some(&title),
        Some(window),
        FileChooserAction::Save,
        Some(&export),
        Some(&cancel),
    );
    let filter = FileFilter::new();
    filter.set_name(Some(&t("MP4 video")));
    filter.add_mime_type("video/mp4");
    filter.add_pattern("*.mp4");
    chooser.add_filter(&filter);
    if !suggested_dir.as_os_str().is_empty() {
        let _ = chooser.set_current_folder(Some(&gio::File::for_path(&suggested_dir)));
    }
    if let Some(name) = suggested.file_name() {
        chooser.set_current_name(&name.to_string_lossy());
    }

    let window = window.clone();
    let state = state.clone();
    let controls = controls.to_vec();
    let spinner = spinner.clone();
    let exporting = exporting.clone();
    let export_button = export_button.clone();
    let export_cancellation = export_cancellation.clone();
    let flow = flow.clone();
    let chooser_slot_response = Rc::downgrade(chooser_slot);
    let export_state = Rc::new(RefCell::new(Some(export_state)));
    chooser.connect_response(move |dialog, response| {
        dialog.hide();
        let selected_file = (response == ResponseType::Accept)
            .then(|| dialog.file())
            .flatten();
        if let Some(chooser_slot) = chooser_slot_response.upgrade() {
            chooser_slot.borrow_mut().take();
        }
        if response != ResponseType::Accept {
            export_flow::release(&flow);
            return;
        }
        let Some(mut path) = selected_file.and_then(|file| file.path()) else {
            export_flow::release(&flow);
            dialogs::show_error(
                &window,
                &t("Export failed"),
                &t("ApexShot could not export this recording."),
                Some("Choose a local file to export."),
            );
            return;
        };
        let is_mp4 = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"));
        if !is_mp4 {
            path.set_extension("mp4");
        }
        let Some(export_state) = export_state.borrow_mut().take() else {
            export_flow::release(&flow);
            return;
        };

        start_card_export(
            &window,
            &state,
            export_state,
            path,
            false,
            flow.clone(),
            &controls,
            &spinner,
            &exporting,
            &export_button,
            &export_cancellation,
        );
    });
    *chooser_slot.borrow_mut() = Some(chooser.clone());
    chooser.show();
}

#[cfg(test)]
mod tests {
    use super::reserve_in_dir;

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        for index in 0u32..1000 {
            let candidate =
                std::env::temp_dir().join(format!("apexshot-{tag}-{}-{index}", std::process::id()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return candidate,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("could not create {candidate:?}: {err}"),
            }
        }
        panic!("no free scratch dir for {tag}");
    }

    #[test]
    fn the_copy_reservation_never_overwrites_an_existing_file() {
        let dir = scratch_dir("reserve");
        std::fs::write(dir.join("clip.mp4"), b"keep me").unwrap();
        let first = reserve_in_dir(&dir, "clip").expect("a free name exists");
        assert_eq!(first, dir.join("clip-1.mp4"));
        assert!(first.exists());
        let second = reserve_in_dir(&dir, "clip").expect("another free name exists");
        assert_eq!(second, dir.join("clip-2.mp4"));
        assert_eq!(
            std::fs::read(dir.join("clip.mp4")).unwrap(),
            b"keep me",
            "the pre-existing export must be untouched",
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_copy_reservation_fails_when_every_name_is_taken() {
        let dir = scratch_dir("reserve-full");
        for index in 0..1000u32 {
            let name = if index == 0 {
                "clip.mp4".to_string()
            } else {
                format!("clip-{index}.mp4")
            };
            std::fs::write(dir.join(name), b"").unwrap();
        }
        assert_eq!(reserve_in_dir(&dir, "clip"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn video_export_shows_busy_feedback_and_restores_it_on_completion_or_worker_failure() {
        let source = include_str!("footer.rs");
        let source = source.split("#[cfg(test)]").next().unwrap();
        let export = source.split("fn wire_export_button(").nth(1).unwrap();
        assert!(export.contains("if exporting.get()"));
        assert!(export.contains("export_flow_active.get()"));
        assert!(export.contains("set_export_button_label(export_button, &t(\"Exporting…\"))"));
        assert!(export.contains("set_export_button_label(&export_button, &idle_label)"));
        assert!(export.contains("control.set_sensitive(false)"));
        let card = include_str!("export_card.rs");
        let hand_backs = card
            .matches("hand_back_to_editor(&handle, &restore, &flow)")
            .count();
        let releases = card.matches("export_flow::release(&flow)").count();
        let restores = card.matches("restore()").count();
        assert!(
            hand_backs >= 1 && releases >= 4 && restores >= 4,
            "success, failure, cancellation, disconnect, and Escape must all hand the editor back; found {hand_backs} hand-backs, {releases} releases, {restores} restores",
        );
        assert!(
            card.contains("connect_parent_notify")
                && card.contains(
                    "terminal.get() {
                hand_back_to_editor(&handle, &restore, &flow);"
                ),
            "an externally dismissed terminal screen still restores and releases",
        );
    }

    #[test]
    fn cloud_and_export_require_video_and_upload_applies_edits() {
        let source = include_str!("footer.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for fn_name in ["fn wire_upload_button", "fn wire_export_button"] {
            let start = source.find(fn_name).expect(fn_name);
            assert!(
                source[start..].contains("has_source_video()"),
                "{fn_name} must no-op when no video is loaded",
            );
        }
        let upload = &source[source.find("fn wire_upload_button").expect("upload wire")..];
        let export_pos = upload.find("export_edited").expect("export current edits");
        let upload_pos = upload.find("upload_file").expect("cloud upload");
        assert!(
            export_pos < upload_pos,
            "Cloud must export current editor edits before uploading",
        );
        let export = &source[source.find("fn wire_export_button").expect("export wire")..];
        let options_pos = export
            .find("export_options::show")
            .expect("export options sheet");
        let save_pos = export.find("FileChooserAction::Save").expect("save dialog");
        assert!(
            options_pos < save_pos,
            "Export must show the options sheet before asking for a save location",
        );
        let chooser = &export[export
            .find("fn choose_export_path")
            .expect("chooser helper")..];
        let response_pos = chooser.find("connect_response").expect("chooser response");
        let card_pos = chooser
            .find("start_card_export")
            .expect("export card start");
        assert!(
            response_pos < card_pos,
            "Export must wait for the save chooser before starting the encode",
        );
        assert!(
            export.contains("chooser_slot.borrow_mut() = Some(chooser.clone())")
                && export.contains("Rc::downgrade(chooser_slot)")
                && export.contains("chooser_slot.borrow_mut().take()"),
            "The native save chooser must stay strongly owned until its response",
        );
        let card = include_str!("export_card.rs");
        assert!(
            card.contains("export_edited_to_cancellable") && card.contains("export_cancellation"),
            "The export worker must observe the editor cancellation token",
        );
    }

    /// Uploading reuses the render the editor already produced while every
    /// input that shaped it is unchanged, and must not delete that file when
    /// the upload is cancelled between the lookup and the transfer.
    #[test]
    fn upload_reuses_an_unchanged_render_without_deleting_it() {
        let source = include_str!("footer.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        let upload = &source[source.find("fn wire_upload_button").expect("upload wire")..];
        let cache = upload
            .find("export_cache::find")
            .expect("cached export lookup");
        let entitlement = upload
            .find("ensure_export_allowed")
            .expect("Studio entitlement preflight");
        let render = upload
            .find("export_edited_to_cancellable")
            .expect("fresh render fallback");
        let network = upload.find("upload_file").expect("cloud upload");
        assert!(
            cache < render && render < network,
            "Upload must look for a reusable render before encoding, and only then upload",
        );
        assert!(
            entitlement < cache,
            "Upload must check the entitlement before reusing a rendered export",
        );
        assert!(
            !upload.contains("remove_file(&path)"),
            "A reused export must survive cancellation between lookup and upload",
        );
    }
}
