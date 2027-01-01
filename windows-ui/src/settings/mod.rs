use crate::config::load_config;
use crate::i18n::{self, t};
use gtk4::{
    prelude::*, Align, Application, ApplicationWindow, Box as GtkBox, Button, CheckButton,
    FileChooserAction, FileChooserNative, Label, Orientation, Overlay as GtkOverlay, ResponseType,
    ScrolledWindow,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    /// The open Settings window's Cloud page, so a `cloud/connect` link can
    /// present it and start the same flow as its own Connect button.
    static CLOUD_CONNECT_TARGET: RefCell<Option<CloudConnectTarget>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct CloudConnectTarget {
    stack: gtk4::glib::WeakRef<gtk4::Stack>,
    connect_btn: gtk4::glib::WeakRef<Button>,
}

#[path = "../../../src/settings/about.rs"]
mod about;
#[cfg(feature = "rune-settings")]
#[path = "../../../src/settings/account.rs"]
#[allow(dead_code)] // Only the account chip's wording is used here.
mod account;
pub(crate) mod actions;
#[path = "../../../src/settings/advanced.rs"]
mod advanced;
#[path = "../../../src/settings/after_capture.rs"]
mod after_capture;
#[path = "../../../src/settings/annotate.rs"]
mod annotate;
mod autosave;
#[path = "../../../src/settings/cloud.rs"]
pub(crate) mod cloud;
mod cloud_login;
#[path = "../../../src/settings/general.rs"]
mod general;
#[path = "../../../src/settings/quick_access.rs"]
mod quick_access;
#[path = "../../../src/settings/recording.rs"]
mod recording;
#[cfg(feature = "rune-settings")]
mod rune_platform;
#[cfg(feature = "rune-settings")]
#[path = "../../../src/settings/rune_settings.rs"]
mod rune_settings;
#[path = "../../../src/settings/screenshots.rs"]
mod screenshots;
#[path = "../../../src/settings/select.rs"]
pub(crate) mod select;
pub(crate) mod shell;
#[path = "../../../src/settings/shortcuts.rs"]
mod shortcuts;
mod shortcuts_status;
mod studio;
mod switches;
#[path = "../../../src/settings/theme_picker.rs"]
mod theme_picker;
#[path = "../../../src/settings/ui_support.rs"]
pub(crate) mod ui_support;
mod usage;
#[cfg(feature = "rune-settings")]
#[path = "../../../src/settings/usage_model.rs"]
mod usage_model;
mod webcam;
pub(crate) mod windowing;

// The first-run entry point starts the tray shell when setup finishes.
pub use self::windowing::launch_shell;

/// Publish the YAML config to the C++ shell's JSON mirror.
pub fn sync_shell_settings() -> anyhow::Result<()> {
    actions::sync_shell_settings_on_start()
}

/// Top inset for page content. The Windows surface removes the page-title row,
/// so the first section needs only a hairline of breathing room.
pub(crate) const PAGE_TOP_MARGIN: i32 = if cfg!(target_os = "windows") { 4 } else { 20 };

use self::{
    actions::{install_checkbox_behaviors, SaveInputs},
    after_capture::build_after_capture_section,
    general::build_general_section,
    quick_access::build_quick_access_section,
    screenshots::build_screenshots_section,
    ui_support::{
        install_settings_css, window_control_button, WindowControl, CAPTION_BUTTON_WIDTH,
        TITLE_BAR_HEIGHT,
    },
    windowing::{prefers_dark_glass_theme, prefers_reduced_transparency},
};

/// The bundled outline glyph for the current theme.
fn themed_icon(dark: bool, dark_icon: &'static str, light_icon: &'static str) -> &'static str {
    if dark {
        dark_icon
    } else {
        light_icon
    }
}

fn page_title<'a>(titles: &'a [String], name: &str) -> Option<&'a str> {
    name.parse::<usize>()
        .ok()
        .and_then(|index| titles.get(index))
        .map(String::as_str)
}

#[cfg(feature = "rune-settings")]
fn capture_exit_is_failure(code: Option<i32>) -> bool {
    code != Some(0)
}

/// Short, user-facing summary of a save failure (full chain goes to stderr).
pub(crate) fn format_save_error(err: &anyhow::Error) -> String {
    const MAX_LEN: usize = 160;
    let root = err
        .chain()
        .last()
        .map(|e| e.to_string())
        .unwrap_or_else(|| err.to_string());
    let compact = root.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= MAX_LEN {
        compact
    } else {
        let truncated: String = compact.chars().take(MAX_LEN.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SettingsToastKind {
    Success,
    Error,
}

pub(crate) fn show_settings_toast(
    toast: &Label,
    generation: &Rc<Cell<u32>>,
    text: &str,
    kind: SettingsToastKind,
    auto_hide: Option<Duration>,
) {
    toast.remove_css_class("settings-toast-success");
    toast.remove_css_class("settings-toast-error");
    match kind {
        SettingsToastKind::Success => toast.add_css_class("settings-toast-success"),
        SettingsToastKind::Error => toast.add_css_class("settings-toast-error"),
    }
    toast.set_text(text);
    toast.set_opacity(1.0);
    toast.queue_draw();

    let gen = generation.get().wrapping_add(1);
    generation.set(gen);

    if let Some(delay) = auto_hide {
        let toast = toast.clone();
        let generation = Rc::clone(generation);
        gtk4::glib::timeout_add_local_once(delay, move || {
            if generation.get() == gen {
                toast.set_opacity(0.0);
                toast.remove_css_class("settings-toast-success");
                toast.remove_css_class("settings-toast-error");
            }
        });
    }
}

/// The page a freshly opened Settings window starts on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InitialPage {
    Default,
    Cloud,
    Studio,
}

pub fn show_settings_window() -> anyhow::Result<()> {
    show_settings_window_with(InitialPage::Default)
}

/// Open Settings on the Cloud page and start the connect flow.
///
/// A second process hands the request to the running window through the
/// `cloud-connect` action instead of opening its own.
pub fn show_settings_window_for_cloud_connect() -> anyhow::Result<()> {
    show_settings_window_with(InitialPage::Cloud)
}

/// Open Settings straight on the Studio page.
pub fn show_settings_window_for_studio() -> anyhow::Result<()> {
    show_settings_window_with(InitialPage::Studio)
}

fn show_settings_window_with(initial_page: InitialPage) -> anyhow::Result<()> {
    #[cfg(feature = "rune-settings")]
    if rune_settings::selected() {
        rune_settings::run(initial_page);
        return Ok(());
    }

    let app = Application::builder()
        .application_id(crate::app_identity::app_id())
        .build();

    install_cloud_connect_action(&app);
    let pending_page = Rc::new(Cell::new(initial_page));

    app.connect_activate(move |application| {
        crate::capture::editor::ui_support::apply_theme_to_gtk();
        crate::platform::sharpen_text();
        let wants_page = pending_page.replace(InitialPage::Default);
        let windows = application.windows();
        if let Some(existing_window) = windows.first() {
            existing_window.present();
            if wants_page == InitialPage::Cloud {
                start_cloud_connect();
            }
            return;
        }
        build_settings_window(application, wants_page);
        if wants_page == InitialPage::Cloud {
            // Let the new window map first so the sign-in card has a parent.
            gtk4::glib::idle_add_local_once(start_cloud_connect);
        }
    });

    if initial_page == InitialPage::Cloud && hand_cloud_connect_to_primary(&app) {
        return Ok(());
    }

    let _ = app.run_with_args::<String>(&[]);
    Ok(())
}

fn install_cloud_connect_action(app: &Application) {
    let action = gtk4::gio::SimpleAction::new("cloud-connect", None);
    let app_weak = app.downgrade();
    action.connect_activate(move |_, _| {
        if let Some(app) = app_weak.upgrade() {
            open_settings_for_cloud_connect(&app);
        }
    });
    app.add_action(&action);
}

fn open_settings_for_cloud_connect(app: &Application) {
    if let Some(window) = app.windows().first() {
        window.present();
    } else {
        build_settings_window(app, InitialPage::Cloud);
    }
    gtk4::glib::idle_add_local_once(start_cloud_connect);
}

fn remember_cloud_connect_target(stack: &gtk4::Stack, connect_btn: &Button) {
    CLOUD_CONNECT_TARGET.with(|slot| {
        *slot.borrow_mut() = Some(CloudConnectTarget {
            stack: stack.downgrade(),
            connect_btn: connect_btn.downgrade(),
        });
    });
}

/// Present the Cloud page and start its Connect button, unless the account is
/// already linked. A live sign-in view is presented instead of asking for
/// another device code.
fn start_cloud_connect() {
    let target = CLOUD_CONNECT_TARGET.with(|slot| slot.borrow().clone());
    let Some(target) = target else {
        return;
    };
    let Some(stack) = target.stack.upgrade() else {
        return;
    };
    stack.set_visible_child_name("6");
    if crate::config::is_cloud_logged_in(&load_config()) {
        return;
    }
    if let Some(connect_btn) = target.connect_btn.upgrade() {
        connect_btn.emit_clicked();
    }
}

/// Hand the action to an instance that already owns the application id.
/// Returns true when this process can exit.
fn hand_cloud_connect_to_primary(app: &Application) -> bool {
    if app.register(None::<&gtk4::gio::Cancellable>).is_err() {
        return false;
    }
    if !app.is_remote() {
        return false;
    }
    app.activate_action("cloud-connect", None);
    if let Some(connection) = app.dbus_connection() {
        let _ = connection.flush_sync(None::<&gtk4::gio::Cancellable>);
    }
    true
}

fn build_settings_window(app: &Application, initial_page: InitialPage) {
    crate::icons::install();

    install_settings_css();
    install_window_css();
    shell::install_css();
    shell::install_type_css();

    let config = load_config().sanitized();
    if let Err(error) = actions::sync_shell_settings_on_start() {
        eprintln!("[settings] Could not synchronize the capture shell: {error:#}");
    }
    i18n::apply_gtk_direction(&config.ui_language);
    let prefers_dark = prefers_dark_glass_theme();
    let reduced_transparency = prefers_reduced_transparency();
    let ui_scale = crate::platform::ui_scale();
    // The shell draws its type and spacing at logical size: the window keeps
    // the roomy frame a scaled display earns without zooming the interface.
    let text_scale = ui_scale.min(1.0);

    let window = ApplicationWindow::builder()
        .application(app)
        .title(t("ApexShot Settings"))
        .icon_name(crate::app_identity::icon_name())
        .default_width(1240)
        .default_height(820)
        .build();

    // The app draws its own title bar, like the Linux window.
    window.set_decorated(false);
    window.add_css_class("editor-window");

    let root_box = GtkBox::new(Orientation::Vertical, 0);
    root_box.add_css_class("editor-root");
    root_box.add_css_class("settings-shell");
    if !prefers_dark {
        root_box.add_css_class("editor-theme-light");
    }
    if reduced_transparency {
        root_box.add_css_class("editor-reduced-transparency");
    }

    let toast = Label::new(Some(&t("")));
    toast.add_css_class("settings-toast");
    toast.set_halign(Align::Center);
    toast.set_valign(Align::Start);
    toast.set_margin_top((52.0 * ui_scale).round() as i32);
    toast.set_opacity(0.0);
    toast.set_visible(true);
    toast.set_can_target(false);
    let toast_generation = Rc::new(Cell::new(0u32));

    let window_overlay = GtkOverlay::new();
    if !prefers_dark {
        window_overlay.add_css_class("editor-theme-light");
    }
    if reduced_transparency {
        window_overlay.add_css_class("editor-reduced-transparency");
    }
    window_overlay.set_child(Some(&root_box));
    window_overlay.add_overlay(&toast);

    // --- LAYOUT SPLIT ---
    let content_split = GtkBox::new(Orientation::Horizontal, 0);
    content_split.set_vexpand(true);
    content_split.set_hexpand(true);

    // The page stack is built before the sidebar: the sidebar's rows are
    // wired to it as they are created.
    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    stack.add_css_class("settings-stack");

    use crate::capture::editor::window::icon_names::custom;
    let pages = [
        (
            t("General"),
            themed_icon(prefers_dark, custom::SETTINGS_2, custom::SETTINGS_2_LIGHT),
        ),
        (
            t("Shortcuts"),
            themed_icon(prefers_dark, custom::KEYBOARD, custom::KEYBOARD_LIGHT),
        ),
        (
            t("Quick Access"),
            themed_icon(
                prefers_dark,
                custom::PANELS_TOP_LEFT,
                custom::PANELS_TOP_LEFT_LIGHT,
            ),
        ),
        (
            t("Recording"),
            themed_icon(prefers_dark, custom::VIDEO, custom::VIDEO_LIGHT),
        ),
        (
            t("Screenshots"),
            themed_icon(prefers_dark, custom::CAMERA, custom::CAMERA_LIGHT),
        ),
        (
            t("Annotate"),
            themed_icon(prefers_dark, custom::PEN_TOOL, custom::PEN_TOOL_LIGHT),
        ),
        (
            t("Cloud"),
            themed_icon(prefers_dark, custom::CLOUD, custom::CLOUD_LIGHT),
        ),
        (
            t("Usage"),
            themed_icon(prefers_dark, custom::USAGE, custom::USAGE_LIGHT),
        ),
        (
            t("Advanced"),
            themed_icon(
                prefers_dark,
                custom::SLIDERS_HORIZONTAL,
                custom::SLIDERS_HORIZONTAL_LIGHT,
            ),
        ),
        (
            t("Studio"),
            themed_icon(prefers_dark, custom::STUDIO, custom::STUDIO_LIGHT),
        ),
        (
            t("About"),
            themed_icon(prefers_dark, custom::ABOUT, custom::ABOUT_LIGHT),
        ),
    ];
    // --- NAVIGATION (SIDEBAR) ---
    let sidebar = shell::build_sidebar(text_scale, TITLE_BAR_HEIGHT * ui_scale, &pages, &stack);
    let sidebar_head = sidebar.head.clone();
    let shell_controls = shell::build_shell_controls();
    sidebar_head.append(&shell_controls.row);

    // The drag lives on the empty part of the head, not the head itself: a
    // drag gesture on the parent claims the press before the toggle can see
    // it, which is what made the first click do nothing.
    let sidebar_drag = GtkBox::new(Orientation::Horizontal, 0);
    sidebar_drag.set_hexpand(true);
    sidebar_drag.set_halign(Align::Fill);
    sidebar_head.append(&sidebar_drag);

    let user_bar = shell::build_user_chip(&config, text_scale, {
        let stack = stack.clone();
        move || stack.set_visible_child_name("6")
    });
    sidebar.wrapper.append(&user_bar);

    let sidebar_revealer = gtk4::Revealer::new();
    sidebar_revealer.set_transition_type(gtk4::RevealerTransitionType::SlideRight);
    sidebar_revealer.set_transition_duration(180);
    sidebar_revealer.set_vexpand(true);
    sidebar_revealer.set_hexpand(false);
    sidebar_revealer.set_child(Some(&sidebar.wrapper));
    sidebar_revealer.set_reveal_child(true);
    content_split.append(&sidebar_revealer);

    // --- BODY (STACK) ---
    let right_col = GtkBox::new(Orientation::Vertical, 0);
    right_col.set_vexpand(true);
    right_col.set_hexpand(true);

    // Custom title bar: a drag handle plus the same close/minimize pills as
    // the Linux window. The sidebar head beside it is draggable too.
    let toolbar = GtkBox::new(Orientation::Horizontal, 0);
    toolbar.add_css_class("settings-window-controls");
    toolbar.set_size_request(-1, (TITLE_BAR_HEIGHT * ui_scale).round() as i32);

    let drag_handle = GtkBox::new(Orientation::Horizontal, 0);
    drag_handle.set_hexpand(true);
    drag_handle.set_halign(Align::Fill);
    drag_handle.set_vexpand(false);
    toolbar.append(&drag_handle);

    let capture_btn = Button::with_label(&t("Quick Capture"));
    capture_btn.add_css_class("settings-capture-btn");
    capture_btn.set_valign(Align::Center);
    capture_btn.update_property(&[gtk4::accessible::Property::Label(&t("Quick Capture"))]);
    toolbar.append(&capture_btn);
    {
        let window = window.clone();
        let toast = toast.clone();
        let toast_generation = Rc::clone(&toast_generation);
        capture_btn.connect_clicked(move |_| {
            window.minimize();
            let window = window.downgrade();
            let toast = toast.downgrade();
            let toast_generation = Rc::clone(&toast_generation);
            gtk4::glib::timeout_add_local_once(Duration::from_millis(150), move || {
                if let Err(error) = windowing::open_quick_capture() {
                    eprintln!("[settings] Failed to start Quick Capture: {error}");
                    if let (Some(window), Some(toast)) = (window.upgrade(), toast.upgrade()) {
                        window.unminimize();
                        window.present();
                        show_settings_toast(
                            &toast,
                            &toast_generation,
                            &t("Could not start Quick Capture. Run `apexshot capture menu` from a terminal."),
                            SettingsToastKind::Error,
                            Some(Duration::from_millis(4000)),
                        );
                    }
                }
            });
        });
    }

    let close_btn = window_control_button(WindowControl::Close, &t("Close"), ui_scale);
    let win_clone = window.clone();
    close_btn.connect_clicked(move |_| win_clone.close());

    let min_btn = window_control_button(WindowControl::Minimize, &t("Minimize"), ui_scale);
    let win_clone = window.clone();
    min_btn.connect_clicked(move |_| win_clone.minimize());

    let right_box = GtkBox::new(Orientation::Horizontal, 0);
    right_box.set_halign(Align::End);
    right_box.set_valign(Align::Fill);
    right_box.append(&min_btn);
    right_box.append(&close_btn);
    toolbar.append(&right_box);

    windowing::install_window_drag(&drag_handle, &window);
    windowing::install_window_drag(&sidebar_drag, &window);

    let general = build_general_section(&config);
    match windowing::autostart_entry_exists() {
        Ok(enabled) => general.start_at_login_check.set_active(enabled),
        Err(error) => {
            general.start_at_login_check.set_sensitive(false);
            general
                .start_at_login_check
                .set_tooltip_text(Some(&format!("Could not read Windows startup: {error}")));
        }
    }
    let after_capture = build_after_capture_section(&config);
    let recordings = recording::build_recording_section(&config);
    let webcam = webcam::build_webcam_group(&config);
    recordings.section.append(&webcam.0);
    let (editor_group, rec_default_video_preset, rec_capture_keystrokes) =
        build_editor_group(&config);
    recordings.section.append(&editor_group);
    let screenshots = build_screenshots_section(&config);
    let advanced = advanced::build_advanced_section(&config);
    let about = about::build_about_section();
    let quick_access = build_quick_access_section(&config);
    let shortcuts = shortcuts::build_shortcuts_section(&config);
    shortcuts::install_shortcut_editors(&shortcuts, &window);
    if std::env::var_os("APEXSHOT_DEBUG_SHORTCUT_DIALOG").is_some() {
        let first = shortcuts.open_file_btn.clone();
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            first.emit_clicked();
        });
    }
    let annotate = annotate::build_annotate_section(&config);
    let cloud = cloud::build_cloud_section(&config);
    let studio = studio::build_studio_section();

    shortcuts_status::install(&shortcuts);
    for button in [
        &shortcuts.open_file_btn,
        &shortcuts.open_clipboard_btn,
        &shortcuts.restore_file_btn,
        &shortcuts.toggle_overlays_btn,
    ] {
        button.set_sensitive(false);
        button.set_tooltip_text(Some(&t(
            "This action requires the Windows image editor or overlay backend.",
        )));
    }
    // The Windows swatches already name their color on hover and to screen
    // readers, so this preference has nothing left to switch.
    annotate.show_color_names_check.set_sensitive(false);
    annotate.show_color_names_check.set_tooltip_text(Some(&t(
        "The Windows image editor names each color when you point at its swatch.",
    )));
    let (cloud_page, cloud_login) = cloud_login::wrap_cloud_page(&cloud.section, {
        let auto_upload_check = cloud.auto_upload_check.clone();
        move || {
            auto_upload_check.set_active(load_config().cloud_auto_upload_after_capture);
        }
    });
    cloud
        .connect_btn
        .connect_clicked(move |_| cloud_login.begin());
    remember_cloud_connect_target(&stack, &cloud.connect_btn);
    let usage = usage::build({
        let stack = stack.clone();
        move || stack.set_visible_child_name("6")
    });

    // Controls that have no Windows implementation yet stay visible but
    // disabled, so the page still documents the setting.
    after_capture.rec_save.set_tooltip_text(Some(&t(
        "When off, recordings remain in the temporary folder for the result card and editor.",
    )));
    general.theme_input.widget().set_tooltip_text(Some(&t(
        "The capture shell currently uses its own dark appearance.",
    )));
    general.show_icon_check.set_sensitive(false);
    general.show_icon_check.set_tooltip_text(Some(&t(
        "The Windows shell uses its tray icon to open capture, Settings, and Quit.",
    )));
    screenshots
        .timer_interval_input
        .widget()
        .set_tooltip_text(Some(&t(
            "The capture toolbar can change the timer for an individual screenshot.",
        )));
    recordings.rec_controls.set_tooltip_text(Some(&t(
        "When hidden, stop the recording from the tray or with its shortcut.",
    )));
    recordings.rec_hidpi.set_tooltip_text(Some(&t(
        "When off, output uses the capture's display scale before applying the maximum resolution.",
    )));
    recordings.rec_notifications.set_active(false);
    recordings.rec_notifications.set_sensitive(false);
    recordings.rec_notifications.set_tooltip_text(Some(&t(
        "Do Not Disturb integration is not available on Windows yet.",
    )));
    advanced
        .telemetry_enabled_check
        .set_active(config.windows_telemetry_enabled);
    advanced.telemetry_hint.set_text(&t(
        "Optional daily heartbeat: app version, Windows, and feature counts. The update window also reports each update download (version and size). No screenshots, paths, or OCR text. APEXSHOT_TELEMETRY=0 turns both off.",
    ));
    advanced.telemetry_enabled_check.set_tooltip_text(Some(&t(
        "Off by default. Turning this on sends anonymous usage statistics.",
    )));
    advanced.ocr_lang_input.widget().set_tooltip_text(Some(&t(
        "Requires the corresponding Windows OCR language pack.",
    )));

    let screenshot_export_location_entry_pick = screenshots.export_location_entry.clone();
    let window_weak_picker = window.downgrade();
    screenshots
        .export_location_browse
        .connect_clicked(move |_| {
            let chooser = FileChooserNative::new(
                Some(&t("Select screenshot save location")),
                window_weak_picker.upgrade().as_ref(),
                FileChooserAction::SelectFolder,
                Some(&t("Select")),
                Some(&t("Cancel")),
            );
            let export_location_entry_pick = screenshot_export_location_entry_pick.clone();
            chooser.connect_response(move |dialog, response| {
                if response == ResponseType::Accept {
                    if let Some(file) = dialog.file() {
                        if let Some(path) = file.path() {
                            export_location_entry_pick.set_text(&path.to_string_lossy());
                        }
                    }
                }
                dialog.hide();
            });
            chooser.show();
        });

    let video_export_location_entry_pick = recordings.video_export_location_entry.clone();
    let window_weak_picker = window.downgrade();
    recordings
        .video_export_location_browse
        .connect_clicked(move |_| {
            let chooser = FileChooserNative::new(
                Some(&t("Select video save location")),
                window_weak_picker.upgrade().as_ref(),
                FileChooserAction::SelectFolder,
                Some(&t("Select")),
                Some(&t("Cancel")),
            );
            let export_location_entry_pick = video_export_location_entry_pick.clone();
            chooser.connect_response(move |dialog, response| {
                if response == ResponseType::Accept {
                    if let Some(file) = dialog.file() {
                        if let Some(path) = file.path() {
                            export_location_entry_pick.set_text(&path.to_string_lossy());
                        }
                    }
                }
                dialog.hide();
            });
            chooser.show();
        });

    let general_tab_section = GtkBox::new(Orientation::Vertical, 0);
    general_tab_section.append(&general.section);
    general_tab_section.append(&after_capture.wrapper);

    fn add_section(
        stack: &gtk4::Stack,
        widget: &impl IsA<gtk4::Widget>,
        name: &str,
        title: &str,
        scale: f64,
    ) {
        let scroller = ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        let pad = (20.0 * scale).round() as i32;
        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.set_margin_top((4.0 * scale).round() as i32);
        vbox.set_margin_bottom((24.0 * scale).round() as i32);
        vbox.set_margin_start(pad);
        vbox.set_margin_end(pad);
        vbox.append(widget);
        scroller.set_child(Some(&vbox));
        let adjustment = scroller.vadjustment();
        adjustment.set_value(adjustment.lower());
        stack.add_titled(&scroller, Some(name), title);
    }

    let mut initial_name: &'static str = match initial_page {
        InitialPage::Cloud => "6",
        InitialPage::Studio => "9",
        InitialPage::Default => "0",
    };
    // Development aid: open a specific page without driving the sidebar.
    if let Ok(page) = std::env::var("APEXSHOT_SETTINGS_PAGE") {
        initial_name = match page.trim().to_ascii_lowercase().as_str() {
            "general" => "0",
            "shortcuts" => "1",
            "quick" | "quick-access" => "2",
            "recording" => "3",
            "screenshots" => "4",
            "annotate" => "5",
            "cloud" => "6",
            "usage" => "7",
            "advanced" => "8",
            "studio" => "9",
            "about" => "10",
            other => match other.parse::<u32>() {
                Ok(0) => "0",
                Ok(1) => "1",
                Ok(2) => "2",
                Ok(3) => "3",
                Ok(4) => "4",
                Ok(5) => "5",
                Ok(6) => "6",
                Ok(7) => "7",
                Ok(8) => "8",
                Ok(9) => "9",
                Ok(10) => "10",
                _ => "0",
            },
        };
    }

    // Attach only the page the window opens on; the rest are attached after
    // the first present so mapping styles and lays out one page, not eleven.
    let mut deferred_pages: Vec<(gtk4::Widget, &'static str, String, f64)> = Vec::new();
    let mut attach_page = |widget: &gtk4::Widget, name: &'static str, title: String, scale: f64| {
        if name == initial_name {
            add_section(&stack, widget, name, &title, scale);
        } else {
            deferred_pages.push((widget.clone(), name, title, scale));
        }
    };
    attach_page(
        &general_tab_section.clone().upcast(),
        "0",
        t("General"),
        text_scale,
    );
    attach_page(
        &shortcuts.section.clone().upcast(),
        "1",
        t("Shortcuts"),
        text_scale,
    );
    attach_page(
        &quick_access.section.clone().upcast(),
        "2",
        t("Quick Access"),
        ui_scale,
    );
    attach_page(
        &recordings.section.clone().upcast(),
        "3",
        t("Recording"),
        text_scale,
    );
    attach_page(
        &screenshots.section.clone().upcast(),
        "4",
        t("Screenshots"),
        ui_scale,
    );
    attach_page(
        &annotate.section.clone().upcast(),
        "5",
        t("Annotate"),
        text_scale,
    );
    attach_page(&cloud_page.clone().upcast(), "6", t("Cloud"), text_scale);
    attach_page(&usage.clone().upcast(), "7", t("Usage"), text_scale);
    attach_page(
        &advanced.section.clone().upcast(),
        "8",
        t("Advanced"),
        text_scale,
    );
    attach_page(&studio.clone().upcast(), "9", t("Studio"), text_scale);
    attach_page(
        &about.section.clone().upcast(),
        "10",
        t("About"),
        text_scale,
    );
    stack.set_visible_child_name(initial_name);

    let page_titles: Vec<String> = pages.iter().map(|(title, _)| title.clone()).collect();
    let initial_title = stack
        .visible_child_name()
        .and_then(|name| page_title(&page_titles, &name).map(str::to_owned))
        .unwrap_or_else(|| t("General"));
    let page_heading = Label::new(Some(&initial_title));
    page_heading.add_css_class("settings-page-title");
    page_heading.set_xalign(0.0);
    page_heading.set_halign(Align::Start);
    page_heading.set_margin_start(22);
    page_heading.set_margin_top(22);
    page_heading.set_margin_bottom(2);

    {
        let page_heading = page_heading.clone();
        stack.connect_visible_child_name_notify(move |stack| {
            let Some(name) = stack.visible_child_name() else {
                return;
            };
            if let Some(title) = page_title(&page_titles, &name) {
                page_heading.set_text(title);
            }
        });
    }

    let content_card = shell::build_content_card(&stack, text_scale, &page_heading);
    shell::wire_sidebar_toggle(
        &shell_controls,
        &sidebar_revealer,
        &sidebar_head,
        &toolbar,
        &content_card,
        text_scale,
    );
    right_col.append(&toolbar);
    right_col.append(&content_card);
    content_split.append(&right_col);
    root_box.append(&content_split);
    window.set_child(Some(&window_overlay));

    // --- SAVE LOGIC ---
    let save_inputs = Rc::new(SaveInputs {
        start_at_login: general.start_at_login_check.clone(),
        play_sounds: general.play_sounds_check.clone(),
        shutter_sound: general.shutter_sound_input.clone(),
        show_menu_bar_icon: general.show_icon_check.clone(),
        screenshot_export_location: screenshots.export_location_entry.clone(),
        screenshot_format: screenshots.format_input.clone(),
        video_export_location: recordings.video_export_location_entry.clone(),
        rec_filename_pattern: recordings.rec_filename_pattern_entry.clone(),
        rec_remember_export_folder: recordings.rec_remember_export_folder.clone(),
        rec_controls: recordings.rec_controls.clone(),
        rec_hidpi: recordings.rec_hidpi.clone(),
        rec_notifications: recordings.rec_notifications.clone(),
        rec_countdown: recordings.rec_countdown.clone(),
        rec_video_max_res: recordings.rec_video_max_res.clone(),
        rec_video_fps: recordings.rec_video_fps.clone(),
        rec_video_quality: recordings.rec_video_quality.clone(),
        rec_video_codec: recordings.rec_video_codec.clone(),
        rec_video_mono: recordings.rec_video_mono.clone(),
        webcam: webcam.1,
        screenshot_quick_access: after_capture.screenshot_after_capture_checks[0].clone(),
        screenshot_copy_to_clipboard: after_capture.screenshot_after_capture_checks[1].clone(),
        screenshot_save: after_capture.screenshot_after_capture_checks[2].clone(),
        screenshot_open_annotate: after_capture.screenshot_after_capture_checks[3].clone(),
        rec_copy_to_clipboard: after_capture.rec_copy_to_clipboard.clone(),
        rec_save: after_capture.rec_save.clone(),
        rec_show_quick_access: after_capture.rec_show_quick_access.clone(),
        rec_open_video_editor: after_capture.rec_open_video_editor.clone(),
        rec_auto_zoom_on_import: after_capture.rec_auto_zoom_on_import.clone(),
        rec_capture_keystrokes,
        rec_default_video_preset,
        quick_access_position: quick_access.position_input.clone(),
        quick_access_overlay_size: quick_access.overlay_size_input.clone(),
        quick_access_auto_close_enabled: quick_access.auto_close_enabled_check.clone(),
        quick_access_auto_close_action: quick_access.auto_close_action_input.clone(),
        quick_access_auto_close_interval: quick_access.auto_close_interval_input.clone(),
        quick_access_close_after_dragging: quick_access.close_after_dragging_check.clone(),
        quick_access_close_after_uploading: quick_access.close_after_uploading_check.clone(),
        screenshot_timer_interval: screenshots.timer_interval_input.clone(),
        screenshot_capture_cursor: screenshots.show_cursor_check.clone(),
        annotate_inverse_arrow: annotate.inverse_arrow_check.clone(),
        annotate_smooth_drawing: annotate.smooth_drawing_check.clone(),
        annotate_draw_shadow: annotate.draw_shadow_check.clone(),
        annotate_auto_expand: annotate.auto_expand_check.clone(),
        annotate_show_color_names: annotate.show_color_names_check.clone(),
        annotate_always_on_top: annotate.always_on_top_check.clone(),
        annotate_close_after_export: annotate.close_after_export_check.clone(),
        annotate_overwrite_original_image: annotate.overwrite_original_image_check.clone(),
        shortcut_open_file: shortcuts.open_file_btn.clone(),
        shortcut_open_from_clipboard: shortcuts.open_clipboard_btn.clone(),
        shortcut_restore_recently_closed: shortcuts.restore_file_btn.clone(),
        shortcut_toggle_overlays: shortcuts.toggle_overlays_btn.clone(),
        shortcut_capture_menu: shortcuts.quick_capture_btn.clone(),
        shortcut_capture_menu_alternate: shortcuts.quick_capture_alternate_btn.clone(),
        shortcut_capture_area: shortcuts.capture_area_btn.clone(),
        shortcut_capture_crosshair: shortcuts.capture_crosshair_btn.clone(),
        shortcut_capture_previous_area: shortcuts.capture_prev_btn.clone(),
        shortcut_capture_fullscreen: shortcuts.capture_fullscreen_btn.clone(),
        shortcut_show_last_preview: shortcuts.show_last_preview_btn.clone(),
        shortcut_save_last_capture: shortcuts.save_last_capture_btn.clone(),
        shortcut_record_screen: shortcuts.record_screen_btn.clone(),
        shortcut_recording_stop_save: shortcuts.recording_stop_save_btn.clone(),
        shortcut_recording_pause: shortcuts.recording_pause_btn.clone(),
        shortcut_recording_restart: shortcuts.recording_restart_btn.clone(),
        shortcut_recording_marker: shortcuts.recording_marker_btn.clone(),
        adv_retina_suffix: advanced.retina_suffix_check.clone(),
        adv_clipboard_mode: screenshots.clipboard_mode_input.clone(),
        adv_ocr_language: advanced.ocr_lang_input.clone(),
        adv_ocr_keep_line_breaks: advanced.ocr_line_breaks_check.clone(),
        ocr_keep_layout: advanced.ocr_keep_layout_check.clone(),
        organizer_auto_name: advanced.organizer_auto_name_check.clone(),
        organizer_name_style: advanced.organizer_name_style_input.clone(),
        telemetry_enabled: advanced.telemetry_enabled_check.clone(),
        cloud_apexshot: cloud.apexshot_check.clone(),
        cloud_xbackbone: cloud.xbackbone_check.clone(),
        cloud_auto_upload: cloud.auto_upload_check.clone(),
        cloud_nudge: cloud.cloud_nudge_check.clone(),
        xbackbone_url: cloud.xb_url_entry.clone(),
        xbackbone_api_token: cloud.xb_token_entry.clone(),
        ui_theme: general.theme_input.clone(),
        ui_language: general.ui_language_input.clone(),
    });

    // --- AUTO-SAVE ---
    // No Save button: every edit is written a moment after the person stops
    // making it, including the last one when the window closes.
    let saver = autosave::AutoSaver::new(
        window.clone(),
        Rc::clone(&save_inputs),
        toast.clone(),
        Rc::clone(&toast_generation),
    );
    install_save_dirty_tracking(&save_inputs, saver.mark_dirty());
    switches::install(&root_box);

    let saver_for_close = Rc::clone(&saver);
    window.connect_close_request(move |_| {
        crate::update::open_windows::unregister();
        saver_for_close.flush();
        gtk4::glib::Propagation::Proceed
    });

    install_checkbox_behaviors(
        &general.play_sounds_check,
        &general.shutter_sound_input,
        &after_capture.screenshot_after_capture_checks[0],
        &after_capture.screenshot_after_capture_checks[1],
        &after_capture.screenshot_after_capture_checks[2],
        &after_capture.screenshot_after_capture_checks[3],
        &after_capture.rec_show_quick_access,
        &after_capture.rec_open_video_editor,
        &quick_access.auto_close_enabled_check,
        &quick_access.auto_close_action_input,
        &quick_access.auto_close_interval_input,
    );

    crate::update::open_windows::register_settings();
    crate::platform::center_on_pointer_screen(&window);
    window.present();
    if !deferred_pages.is_empty() {
        let stack = stack.clone();
        gtk4::glib::idle_add_local_once(move || {
            for (widget, name, title, scale) in deferred_pages {
                add_section(&stack, &widget, name, &title, scale);
            }
        });
    }
    crate::update_ui::present_if_needed(&window_overlay);
}

/// Rebuild the window in place after a change the widget tree cannot re-apply:
/// the light/dark theme and the reading direction both need fresh widgets.
pub(crate) fn rebuild_settings_window(window: &ApplicationWindow) {
    if let Some(app) = window.application() {
        window.close();
        build_settings_window(&app, InitialPage::Default);
    }
}

pub(crate) fn install_window_css() {
    use gtk4::CssProvider;
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };

    let scale = crate::platform::ui_scale();
    let px = |value: f64| (value * scale).round() as i32;
    let mut css = format!(
        "window.editor-window {{ background-color:transparent; border:none; box-shadow:none; }} \
         .editor-root {{ border:1px solid rgba(255,255,255,0.12); border-radius:12px; font-size:{}px; }} \
         .editor-root.editor-theme-light {{ border:1px solid rgba(17,24,39,0.12); }} \
         .settings-sidebar-wrapper {{ border-radius:12px 0 0 12px; }} \
         .settings-window-controls {{ border-bottom:none; border-radius:0 12px 0 0; }} \
         .settings-nav-label {{ font-size:{}px; }} \
         .settings-nav-item {{ min-height:{}px; padding:{}px 10px; }} \
         .settings-group-title {{ font-size:{}px; margin-top:{}px; margin-bottom:{}px; }} \
         .settings-sub-option {{ font-size:{}px; }} \
         .settings-sub-option-hint {{ font-size:{}px; }} \
         .settings-table-header {{ font-size:{}px; }} \
         .settings-table-row {{ padding:{}px 14px; }} \
         .settings-sidebar-title {{ font-size:{}px; }} \
         button {{ min-height:{}px; }} \
         .settings-save-btn {{ font-size:{}px; min-height:{}px; }} \
         .settings-primary-btn {{ font-size:{}px; min-height:{}px; }} \
         button.settings-select {{ min-height:{}px; padding:{}px 10px; }} \
         button.settings-select label {{ font-size:{}px; }}",
        px(13.0),
        px(13.0),
        px(20.0),
        px(3.0),
        px(11.0),
        px(4.0),
        px(4.0),
        px(12.5),
        px(12.0),
        px(13.0),
        px(9.0),
        px(17.0),
        px(22.0),
        px(13.0),
        px(22.0),
        px(13.0),
        px(22.0),
        px(26.0),
        px(1.0),
        px(12.0),
    );
    css.push_str(&format!(
        " .history-root .history-header-search {{ min-height:{}px; }} \
         .history-root .history-header-refresh {{ min-width:{}px; min-height:{}px; margin-right:{}px; }} \
         .history-root .recent-captures-title {{ font-weight:600; letter-spacing:-0.1px; opacity:0.85; }} \
         .history-root .recent-captures-card-title {{ font-weight:500; }}",
        px(26.0),
        px(26.0),
        px(26.0),
        px(4.0),
    ));
    css.push_str(
        " .settings-window-controls button.settings-capture-btn { \
             background-image:none; background-color:#ff670d; color:white; \
             border:none; border-radius:8px; min-height:28px; padding:0 14px; \
             margin-right:8px; font-size:13px; font-weight:600; box-shadow:none; } \
         .settings-window-controls button.settings-capture-btn:hover, \
         .settings-window-controls button.settings-capture-btn:focus { \
             background-image:none; background-color:#ff7c2f; color:white; } \
         .settings-window-controls button.settings-capture-btn:active { \
             background-image:none; background-color:#e85d0b; color:white; }",
    );

    let provider = CssProvider::new();
    provider.load_from_data(&css);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // Caption buttons: the flat, full-height targets the system draws in a
    // title bar's top-right corner, packed against each other at the bar's
    // height. Installed last so the editor sheets' pill styling cannot win.
    let caption_css = format!(
        " .settings-window-controls {{ min-height:{}px; padding:0; }} \
         button.caption-btn {{ \
             min-width:{}px; min-height:{}px; padding:0; margin:0; \
             border:none; border-radius:0; box-shadow:none; \
             background:transparent; background-image:none; \
             color:alpha(white, 0.90); }} \
         button.caption-btn:hover {{ \
             background:rgba(255,255,255,0.08); background-image:none; \
             border:none; color:#ffffff; }} \
         button.caption-btn:active {{ \
             background:rgba(255,255,255,0.12); background-image:none; \
             border:none; color:#ffffff; }} \
         button.caption-btn:focus, button.caption-btn:hover:focus {{ \
             background-image:none; border:none; box-shadow:none; outline:none; }} \
         button.caption-btn-close {{ border-radius:0 12px 0 0; }} \
         button.caption-btn-close:hover, button.caption-btn-close:hover:focus {{ \
             background:#e81123; border-radius:0 12px 0 0; color:#ffffff; }} \
         button.caption-btn-close:active {{ \
             background:#c50f1f; border-radius:0 12px 0 0; color:#ffffff; }} \
         .editor-theme-light button.caption-btn {{ color:alpha(#111827, 0.80); }} \
         .editor-theme-light button.caption-btn:hover {{ \
             background:alpha(#111827, 0.10); color:alpha(#111827, 0.92); }} \
         .editor-theme-light button.caption-btn:active {{ \
             background:alpha(#111827, 0.14); color:alpha(#111827, 0.92); }} \
         .editor-theme-light button.caption-btn-close:hover, \
         .editor-theme-light button.caption-btn-close:hover:focus, \
         .editor-theme-light button.caption-btn-close:active {{ \
             background:#e81123; color:#ffffff; }}",
        px(TITLE_BAR_HEIGHT),
        px(CAPTION_BUTTON_WIDTH),
        px(TITLE_BAR_HEIGHT),
    );
    let caption_provider = CssProvider::new();
    caption_provider.load_from_data(&caption_css);
    gtk4::style_context_add_provider_for_display(
        &display,
        &caption_provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 8,
    );
}

/// The Editor group of the Recording page: the preset a new recording opens
/// in the video editor with.
fn build_editor_group(
    config: &crate::config::AppConfig,
) -> (GtkBox, select::SettingsSelect, CheckButton) {
    let group = GtkBox::new(Orientation::Vertical, 14);
    group.set_halign(Align::Fill);
    group.set_valign(Align::Start);
    group.set_hexpand(true);

    let title = Label::new(Some(&t("Editor")));
    title.add_css_class("settings-group-title");
    title.set_xalign(0.0);
    title.set_halign(Align::Start);
    title.set_margin_bottom(8);
    group.append(&title);

    let frame = GtkBox::new(Orientation::Vertical, 0);
    frame.add_css_class("settings-table-frame");
    frame.set_margin_bottom(24);
    frame.set_margin_start(4);
    frame.set_margin_end(4);

    let configured_id = config.rec_video_default_preset.clone().unwrap_or_default();
    let mut choices = crate::video_editor::preset_choices();
    if !choices.iter().any(|(id, _)| id == &configured_id) {
        choices.push((configured_id.clone(), t("Unavailable preset")));
    }
    let capture_keys = CheckButton::new();
    capture_keys.set_active(config.rec_capture_keystrokes);
    frame.append(&webcam::row(
        "Record keystrokes",
        Some("Key presses are saved beside the recording so the editor can show keyboard shortcuts. Off by default."),
        &capture_keys,
    ));
    let preset = select::SettingsSelect::new(choices, &configured_id);
    frame.append(&webcam::row("Default video preset", None, preset.widget()));

    group.append(&frame);
    (group, preset, capture_keys)
}

/// Wire every settings control so any edit reaches the auto-saver.
fn install_save_dirty_tracking(inputs: &Rc<SaveInputs>, mark_dirty: Rc<dyn Fn()>) {
    let wire_check = |check: &gtk4::CheckButton| {
        let mark_dirty = Rc::clone(&mark_dirty);
        check.connect_toggled(move |_| mark_dirty());
    };
    let wire_combo = |combo: &select::SettingsSelect| {
        let mark_dirty = Rc::clone(&mark_dirty);
        combo.connect_changed(move || mark_dirty());
    };
    let wire_entry = |entry: &gtk4::Entry| {
        let mark_dirty = Rc::clone(&mark_dirty);
        entry.connect_changed(move |_| mark_dirty());
    };
    let wire_scale = |scale: &gtk4::Scale| {
        let mark_dirty = Rc::clone(&mark_dirty);
        scale.connect_value_changed(move |_| mark_dirty());
    };
    let wire_theme = |picker: &theme_picker::ThemePicker| {
        let mark_dirty = Rc::clone(&mark_dirty);
        picker.connect_changed(move || mark_dirty());
    };
    let wire_shortcut_btn = |button: &Button| {
        let mark_dirty = Rc::clone(&mark_dirty);
        button.connect_notify_local(Some("label"), move |_, _| mark_dirty());
    };

    wire_check(&inputs.start_at_login);
    wire_check(&inputs.play_sounds);
    wire_combo(&inputs.shutter_sound);
    wire_combo(&inputs.ui_language);
    wire_check(&inputs.show_menu_bar_icon);
    wire_entry(&inputs.screenshot_export_location);
    wire_combo(&inputs.screenshot_format);
    wire_entry(&inputs.video_export_location);
    wire_entry(&inputs.rec_filename_pattern);
    wire_check(&inputs.rec_remember_export_folder);
    wire_check(&inputs.rec_controls);
    wire_check(&inputs.rec_hidpi);
    wire_check(&inputs.rec_notifications);
    wire_check(&inputs.rec_countdown);
    wire_combo(&inputs.rec_video_max_res);
    wire_combo(&inputs.rec_video_fps);
    wire_combo(&inputs.rec_video_quality);
    wire_combo(&inputs.rec_video_codec);
    wire_check(&inputs.rec_video_mono);
    inputs.webcam.install_dirty_tracking(Rc::clone(&mark_dirty));
    wire_check(&inputs.screenshot_quick_access);
    wire_check(&inputs.screenshot_copy_to_clipboard);
    wire_check(&inputs.screenshot_save);
    wire_check(&inputs.screenshot_open_annotate);
    wire_check(&inputs.rec_copy_to_clipboard);
    wire_check(&inputs.rec_save);
    wire_check(&inputs.rec_show_quick_access);
    wire_check(&inputs.rec_open_video_editor);
    wire_check(&inputs.rec_auto_zoom_on_import);
    wire_check(&inputs.rec_capture_keystrokes);
    wire_combo(&inputs.rec_default_video_preset);
    wire_combo(&inputs.quick_access_position);
    wire_scale(&inputs.quick_access_overlay_size);
    wire_check(&inputs.quick_access_auto_close_enabled);
    wire_combo(&inputs.quick_access_auto_close_action);
    wire_combo(&inputs.quick_access_auto_close_interval);
    wire_check(&inputs.quick_access_close_after_dragging);
    wire_check(&inputs.quick_access_close_after_uploading);
    wire_combo(&inputs.screenshot_timer_interval);
    wire_check(&inputs.screenshot_capture_cursor);
    wire_check(&inputs.annotate_inverse_arrow);
    wire_check(&inputs.annotate_smooth_drawing);
    wire_check(&inputs.annotate_draw_shadow);
    wire_check(&inputs.annotate_auto_expand);
    wire_check(&inputs.annotate_show_color_names);
    wire_check(&inputs.annotate_always_on_top);
    wire_check(&inputs.annotate_close_after_export);
    wire_check(&inputs.annotate_overwrite_original_image);
    wire_shortcut_btn(&inputs.shortcut_open_file);
    wire_shortcut_btn(&inputs.shortcut_open_from_clipboard);
    wire_shortcut_btn(&inputs.shortcut_restore_recently_closed);
    wire_shortcut_btn(&inputs.shortcut_toggle_overlays);
    wire_shortcut_btn(&inputs.shortcut_capture_menu);
    wire_shortcut_btn(&inputs.shortcut_capture_menu_alternate);
    wire_shortcut_btn(&inputs.shortcut_capture_area);
    wire_shortcut_btn(&inputs.shortcut_capture_crosshair);
    wire_shortcut_btn(&inputs.shortcut_capture_previous_area);
    wire_shortcut_btn(&inputs.shortcut_capture_fullscreen);
    wire_shortcut_btn(&inputs.shortcut_show_last_preview);
    wire_shortcut_btn(&inputs.shortcut_save_last_capture);
    wire_shortcut_btn(&inputs.shortcut_record_screen);
    wire_shortcut_btn(&inputs.shortcut_recording_stop_save);
    wire_shortcut_btn(&inputs.shortcut_recording_pause);
    wire_shortcut_btn(&inputs.shortcut_recording_restart);
    wire_shortcut_btn(&inputs.shortcut_recording_marker);
    wire_check(&inputs.adv_retina_suffix);
    wire_combo(&inputs.adv_clipboard_mode);
    wire_combo(&inputs.adv_ocr_language);
    wire_check(&inputs.adv_ocr_keep_line_breaks);
    wire_check(&inputs.ocr_keep_layout);
    wire_check(&inputs.organizer_auto_name);
    wire_combo(&inputs.organizer_name_style);
    wire_check(&inputs.telemetry_enabled);
    wire_check(&inputs.cloud_apexshot);
    wire_check(&inputs.cloud_xbackbone);
    wire_check(&inputs.cloud_auto_upload);
    wire_check(&inputs.cloud_nudge);
    wire_entry(&inputs.xbackbone_url);
    wire_entry(&inputs.xbackbone_api_token);
    wire_theme(&inputs.ui_theme);
}

#[cfg(test)]
mod tests {
    use super::page_title;

    #[test]
    fn selected_page_title_matches_the_stack_name() {
        let titles = vec!["General".to_string(), "Cloud".to_string()];
        assert_eq!(page_title(&titles, "0"), Some("General"));
        assert_eq!(page_title(&titles, "1"), Some("Cloud"));
        assert_eq!(page_title(&titles, "2"), None);
        assert_eq!(page_title(&titles, "invalid"), None);
    }
}
