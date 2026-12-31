//! What each ported page holds. The window draws these, and search reads the
//! same list, so a setting added here can be found.
//!
//! Titles and explanations are the GTK window's where it has them.

use super::{Field, Page};
use crate::config::{AppConfig, DEFAULT_SHUTTER_SOUND};
use crate::i18n::{t, UI_LANGUAGES};
use crate::settings::theme_picker::theme_caption;

/// What the desktop this window runs on can do.
#[derive(Clone, Copy, Default)]
pub(super) struct Desktop {
    /// The app plays the capture sound itself, so it can be changed.
    pub custom_shutter_sound: bool,
    pub portal_only: bool,
}

pub(super) struct Section {
    pub title: String,
    pub hint: Option<String>,
    /// Why the section cannot be changed here.
    pub locked: Option<String>,
    pub rows: Vec<Row>,
}

pub(super) struct Row {
    /// Names the row to search, focus and tests.
    pub id: &'static str,
    pub title: String,
    pub hint: Option<String>,
    pub enabled: bool,
    pub control: Control,
}

pub(super) type SetFlag = fn(&mut AppConfig, bool);
pub(super) type SetChoice = fn(&mut AppConfig, &str);
pub(super) type SetShortcut = fn(&mut AppConfig, String);

pub(super) struct Choice {
    pub id: &'static str,
    pub label: String,
}

pub(super) struct Choices {
    pub options: Vec<Choice>,
    pub value: String,
    pub set: SetChoice,
}

impl Choices {
    pub(super) fn selected_label(&self) -> &str {
        self.options
            .iter()
            .find(|choice| choice.id == self.value)
            .or_else(|| self.options.first())
            .map_or("", |choice| &choice.label)
    }
}

pub(super) struct Check {
    pub id: &'static str,
    pub label: String,
    pub on: bool,
    pub set: SetFlag,
}

pub(super) enum Control {
    /// The title and explanation are all there is.
    Note,
    Switch {
        on: bool,
        set: SetFlag,
    },
    Select(Choices),
    Segments(Choices),
    Radios(Choices),
    Themes(Choices),
    Slider {
        value: f32,
        min: f32,
        max: f32,
        step: f32,
        text: String,
        set: fn(&mut AppConfig, f32),
    },
    Folder(Field),
    Entry(Field),
    Checks(Vec<Check>),
    /// A key combination, recorded from the keyboard.
    Shortcut {
        value: String,
        set: SetShortcut,
    },
    /// A token, hidden until asked for.
    Secret(Field),
    /// The XBackBone connection test and what it said.
    Test,
    /// A page to read in the browser.
    Link {
        label: String,
        url: &'static str,
    },
}

fn setting_row(id: &'static str, title: String, control: Control) -> Row {
    Row {
        id,
        title,
        hint: None,
        enabled: true,
        control,
    }
}

impl Row {
    fn hint(mut self, hint: String) -> Self {
        self.hint = Some(hint);
        self
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

fn section(title: String, rows: Vec<Row>) -> Section {
    Section {
        title,
        hint: None,
        locked: None,
        rows,
    }
}

impl Section {
    fn hint(mut self, hint: String) -> Self {
        self.hint = Some(hint);
        self
    }

    fn locked(mut self, why: Option<String>) -> Self {
        self.locked = why;
        self
    }
}

fn flag_row(id: &'static str, title: String, on: bool, set: SetFlag) -> Row {
    setting_row(id, title, Control::Switch { on, set })
}

fn choices<const N: usize>(
    options: [(&'static str, String); N],
    value: impl Into<String>,
    set: SetChoice,
) -> Choices {
    Choices {
        options: options
            .into_iter()
            .map(|(id, label)| Choice { id, label })
            .collect(),
        value: value.into(),
        set,
    }
}

fn check(id: &'static str, label: String, on: bool, set: SetFlag) -> Check {
    Check { id, label, on, set }
}

/// A control's setting in words, for the notice after it is saved. `part`
/// names the box in a row of them.
pub(super) fn value_words(control: &Control, part: &str) -> Option<String> {
    let state = |on: bool| if on { t("On") } else { t("Off") };
    match control {
        Control::Switch { on, .. } => Some(state(*on)),
        Control::Select(choices)
        | Control::Segments(choices)
        | Control::Radios(choices)
        | Control::Themes(choices) => Some(choices.selected_label().to_string()),
        Control::Slider { text, .. } => Some(text.clone()),
        Control::Checks(checks) => checks
            .iter()
            .find(|check| check.id == part)
            .map(|check| format!("{} {}", check.label, state(check.on))),
        Control::Shortcut { value, .. } if value.is_empty() => Some(t("Disabled")),
        Control::Shortcut { value, .. } => Some(value.clone()),
        _ => None,
    }
}

/// A shortcut row. The classic window's labels end in a colon.
fn key_row(id: &'static str, label: String, value: &str, set: SetShortcut) -> Row {
    let title = label.trim_end_matches([':', '：']).trim_end().to_string();
    let control = Control::Shortcut {
        value: value.to_string(),
        set,
    };
    setting_row(id, title, control)
}

/// A page's settings. Usage, Studio and About draw themselves and have none,
/// and Cloud adds its account above these.
pub(super) fn sections(page: Page, config: &AppConfig, desktop: Desktop) -> Vec<Section> {
    match page {
        Page::General => general(config, desktop),
        Page::QuickAccess => quick_access(config),
        Page::Recording => recording(config, desktop),
        Page::Screenshots => screenshots(config),
        Page::Annotate => annotate(config),
        Page::Advanced => advanced(config),
        Page::Shortcuts => shortcuts(config),
        Page::Cloud => cloud(config),
        Page::Usage | Page::Studio | Page::About => Vec::new(),
    }
}

fn shortcuts(config: &AppConfig) -> Vec<Section> {
    let general = vec![
        key_row(
            "shortcut-open-file",
            t("Open File:"),
            &config.shortcut_open_file,
            |c, keys| c.shortcut_open_file = keys,
        ),
        key_row(
            "shortcut-open-clipboard",
            t("Open From Clipboard:"),
            &config.shortcut_open_from_clipboard,
            |c, keys| c.shortcut_open_from_clipboard = keys,
        ),
        key_row(
            "shortcut-restore-closed",
            t("Restore Recently Closed File:"),
            &config.shortcut_restore_recently_closed,
            |c, keys| c.shortcut_restore_recently_closed = keys,
        ),
        key_row(
            "shortcut-toggle-overlays",
            t("Hide/Show Overlays:"),
            &config.shortcut_toggle_overlays,
            |c, keys| c.shortcut_toggle_overlays = keys,
        ),
    ];
    let screenshots = vec![
        key_row(
            "shortcut-quick-capture",
            t("Quick Capture"),
            &config.shortcut_capture_menu,
            |c, keys| c.shortcut_capture_menu = keys,
        )
        .hint(t("Open the screenshot and recording menu")),
        key_row(
            "shortcut-capture-area",
            t("Capture Area:"),
            &config.shortcut_capture_area,
            |c, keys| c.shortcut_capture_area = keys,
        )
        .hint(t("Drag to select an area of the screen")),
        key_row(
            "shortcut-crosshair",
            t("Crosshair Capture:"),
            &config.shortcut_capture_crosshair,
            |c, keys| c.shortcut_capture_crosshair = keys,
        ),
        key_row(
            "shortcut-previous-area",
            t("Capture Previous Area:"),
            &config.shortcut_capture_previous_area,
            |c, keys| c.shortcut_capture_previous_area = keys,
        ),
        key_row(
            "shortcut-full-screen",
            t("Capture Full Screen:"),
            &config.shortcut_capture_fullscreen,
            |c, keys| c.shortcut_capture_fullscreen = keys,
        ),
        key_row(
            "shortcut-last-preview",
            t("Show Last Preview:"),
            &config.shortcut_show_last_preview,
            |c, keys| c.shortcut_show_last_preview = keys,
        ),
        key_row(
            "shortcut-save-last",
            t("Save Last Screenshot:"),
            &config.shortcut_save_last_capture,
            |c, keys| c.shortcut_save_last_capture = keys,
        ),
    ];
    let recording = vec![
        key_row(
            "shortcut-record-screen",
            t("Record Screen:"),
            &config.shortcut_record_screen,
            |c, keys| c.shortcut_record_screen = keys,
        ),
        key_row(
            "shortcut-stop-recording",
            t("Stop and Save Recording:"),
            &config.shortcut_recording_stop_save,
            |c, keys| c.shortcut_recording_stop_save = keys,
        )
        .hint(t("Only during recording")),
    ];
    vec![
        section(t("General"), general),
        section(t("Screenshots"), screenshots),
        section(t("Recording"), recording),
    ]
}

fn cloud(config: &AppConfig) -> Vec<Section> {
    let destination = choices(
        [
            ("apexshot", t("ApexShot Cloud")),
            ("xbackbone", t("XBackBone (self-hosted)")),
        ],
        config.cloud_destination.clone(),
        |c, value| c.cloud_destination = value.to_string(),
    );
    let uploads = vec![
        setting_row(
            "upload-destination",
            t("Upload with"),
            Control::Radios(destination),
        ),
        flag_row(
            "auto-upload",
            t("Upload after capture"),
            config.cloud_auto_upload_after_capture,
            |c, on| c.cloud_auto_upload_after_capture = on,
        )
        .hint(t(
            "Uploads each saved screenshot and copies the share link. Does nothing until you Connect.",
        )),
        flag_row(
            "cloud-nudge",
            t("Suggest ApexShot Cloud when copying"),
            config.cloud_nudge_enabled,
            |c, on| c.cloud_nudge_enabled = on,
        ),
    ];
    let xbackbone = vec![
        setting_row(
            "xbackbone-url",
            t("Instance URL"),
            Control::Entry(Field::XbackboneUrl),
        ),
        setting_row(
            "xbackbone-token",
            t("API token"),
            Control::Secret(Field::XbackboneToken),
        ),
        setting_row("xbackbone-test", t("Verify setup"), Control::Test),
        setting_row(
            "xbackbone-docs",
            t("Documentation"),
            Control::Link {
                label: t("Open XBackBone API docs"),
                url: "https://xbackbone.app/clients/api",
            },
        ),
    ];
    vec![
        section(t("Upload destination"), uploads),
        section(t("XBackBone instance"), xbackbone).hint(t(
            "Generate a token in your XBackBone instance → Profile → Tokens, with the resource:upload ability.",
        )),
    ]
}

fn general(config: &AppConfig, desktop: Desktop) -> Vec<Section> {
    let theme = choices(
        [
            ("system", theme_caption("system")),
            ("light", theme_caption("light")),
            ("dark", theme_caption("dark")),
        ],
        config.ui_theme.clone(),
        |c, value| c.ui_theme = value.to_string(),
    );
    let language = Choices {
        options: UI_LANGUAGES
            .iter()
            .map(|language| Choice {
                id: language.code,
                label: if language.code == crate::i18n::SYSTEM_LANGUAGE {
                    t("System default")
                } else {
                    language.native_name.to_string()
                },
            })
            .collect(),
        value: crate::i18n::sanitize_ui_language(&config.ui_language),
        set: |c, value| c.ui_language = crate::i18n::sanitize_ui_language(value),
    };

    // Where the desktop plays the capture sound, ApexShot plays none and has
    // nothing to offer.
    let sound_locked = (!desktop.custom_shutter_sound).then(|| {
        t("Your desktop controls the capture sound on this route, so ApexShot cannot replace or disable it here and will not play an additional sound.")
    });
    let sound = if ["Camera", "Classic", "Pop", "None"].contains(&config.shutter_sound.as_str()) {
        config.shutter_sound.clone()
    } else {
        DEFAULT_SHUTTER_SOUND.to_string()
    };

    let mut shutter = setting_row(
        "shutter-sound",
        t("Shutter sound"),
        Control::Select(choices(
            [
                ("Camera", t("Camera")),
                ("Classic", t("Classic")),
                ("Pop", t("Pop")),
                ("None", t("None")),
            ],
            sound,
            |c, value| c.shutter_sound = value.to_string(),
        )),
    )
    .enabled(desktop.custom_shutter_sound && config.play_sounds);
    if desktop.custom_shutter_sound {
        shutter = shutter.hint(t(
            "Played once, when the capture freezes. Saving or cropping stays silent.",
        ));
    }

    let screenshot = |id, on, set| check(id, t("Screenshot"), on, set);
    let recorded = |id, on, set| check(id, t("Recording"), on, set);
    let after = vec![
        setting_row(
            "after-quick-access",
            t("Show Quick Access overlay"),
            Control::Checks(vec![screenshot(
                "screenshot",
                config.after_capture_show_quick_access,
                |c, on| {
                    c.after_capture_show_quick_access = on;
                    // The overlay and the editor are alternatives.
                    if on {
                        c.after_capture_open_annotate = false;
                    }
                },
            )]),
        ),
        setting_row(
            "after-copy",
            t("Copy to clipboard"),
            Control::Checks(vec![
                screenshot(
                    "screenshot",
                    config.after_capture_copy_file_to_clipboard,
                    |c, on| c.after_capture_copy_file_to_clipboard = on,
                ),
                recorded(
                    "recording",
                    config.rec_after_capture_copy_to_clipboard,
                    |c, on| c.rec_after_capture_copy_to_clipboard = on,
                ),
            ]),
        ),
        setting_row(
            "after-save",
            t("Save"),
            Control::Checks(vec![
                screenshot("screenshot", config.after_capture_save, |c, on| {
                    c.after_capture_save = on
                }),
                recorded("recording", config.rec_after_capture_save, |c, on| {
                    c.rec_after_capture_save = on
                }),
            ]),
        ),
        setting_row(
            "after-annotate",
            t("Open Annotate tool"),
            Control::Checks(vec![screenshot(
                "screenshot",
                config.after_capture_open_annotate,
                |c, on| {
                    c.after_capture_open_annotate = on;
                    if on {
                        c.after_capture_show_quick_access = false;
                    }
                },
            )]),
        ),
        setting_row(
            "after-video-editor",
            t("Open Video Editor"),
            Control::Checks(vec![recorded(
                "recording",
                config.rec_video_open_editor,
                |c, on| c.rec_video_open_editor = on,
            )]),
        ),
        setting_row(
            "after-auto-zoom",
            t("Automatic zoom on import"),
            Control::Checks(vec![recorded(
                "recording",
                config.rec_video_auto_zoom_on_import,
                |c, on| c.rec_video_auto_zoom_on_import = on,
            )]),
        ),
    ];

    vec![
        section(
            t("Appearance"),
            vec![setting_row("theme", t("Theme"), Control::Themes(theme))],
        )
        .hint(t("Choose how ApexShot looks.")),
        section(
            t("Language"),
            vec![setting_row(
                "language",
                t("Display language"),
                Control::Select(language),
            )],
        )
        .hint(t(
            "System default uses your desktop language. Changes are saved automatically.",
        )),
        section(
            t("Startup"),
            vec![flag_row(
                "start-at-login",
                t("Start at login"),
                config.start_at_login,
                |c, on| c.start_at_login = on,
            )],
        )
        .hint(t("Choose what happens when you sign in.")),
        section(
            t("Sounds"),
            vec![
                flag_row(
                    "play-sounds",
                    t("Play sounds"),
                    config.play_sounds && desktop.custom_shutter_sound,
                    |c, on| c.play_sounds = on,
                )
                .enabled(desktop.custom_shutter_sound),
                shutter,
            ],
        )
        .hint(t("Control the sound ApexShot makes when it captures."))
        .locked(sound_locked),
        section(
            t("System tray"),
            vec![flag_row(
                "tray-icon",
                t("Show tray icon"),
                config.show_menu_bar_icon,
                |c, on| c.show_menu_bar_icon = on,
            )],
        )
        .hint(t("Start captures from the icon in your panel.")),
        section(t("After capture"), after).hint(t(
            "Here you can decide what should happen after taking a screenshot or recording your screen.",
        )),
    ]
}

fn quick_access(config: &AppConfig) -> Vec<Section> {
    let auto_close = config.quick_access_auto_close_enabled;
    let interval = choices(
        [
            ("5", t("5 Seconds")),
            ("10", t("10 Seconds")),
            ("30", t("30 Seconds")),
            ("60", t("1 Minute")),
        ],
        config.quick_access_auto_close_interval.to_string(),
        |c, value| c.quick_access_auto_close_interval = value.parse().unwrap_or(30),
    );
    vec![
        section(
            t("Overlay"),
            vec![
                setting_row(
                    "overlay-position",
                    t("Position"),
                    Control::Segments(choices(
                        [("Left", t("Left")), ("Right", t("Right"))],
                        config.quick_access_position.clone(),
                        |c, value| c.quick_access_position = value.to_string(),
                    )),
                ),
                setting_row(
                    "overlay-size",
                    t("Overlay size"),
                    Control::Slider {
                        value: config.quick_access_overlay_size as f32,
                        min: 0.5,
                        max: 1.5,
                        step: 0.1,
                        text: format!(
                            "{}%",
                            (config.quick_access_overlay_size * 100.0).round() as i32
                        ),
                        // Stored in tenths, as the GTK slider steps.
                        set: |c, value| {
                            c.quick_access_overlay_size = (f64::from(value) * 10.0).round() / 10.0
                        },
                    },
                ),
            ],
        )
        .hint(t("The card that appears after a capture.")),
        section(
            t("Auto-close"),
            vec![
                flag_row(
                    "auto-close",
                    t("Automatically close window"),
                    auto_close,
                    |c, on| c.quick_access_auto_close_enabled = on,
                ),
                setting_row(
                    "auto-close-action",
                    t("Action"),
                    Control::Segments(choices(
                        [("Close", t("Close")), ("Hide", t("Hide (stay in Tray)"))],
                        config.quick_access_auto_close_action.clone(),
                        |c, value| c.quick_access_auto_close_action = value.to_string(),
                    )),
                )
                .enabled(auto_close),
                setting_row(
                    "auto-close-interval",
                    t("Interval"),
                    Control::Select(interval),
                )
                .enabled(auto_close),
            ],
        )
        .hint(t("Decide whether the card leaves on its own.")),
        section(
            t("Behaviors"),
            vec![
                flag_row(
                    "close-after-dragging",
                    t("Close window after dragging"),
                    config.quick_access_close_after_dragging,
                    |c, on| c.quick_access_close_after_dragging = on,
                ),
                flag_row(
                    "close-after-uploading",
                    t("Close window after uploading"),
                    config.quick_access_close_after_uploading,
                    |c, on| c.quick_access_close_after_uploading = on,
                ),
            ],
        ),
    ]
}

fn recording(config: &AppConfig, desktop: Desktop) -> Vec<Section> {
    let resolution = choices(
        [
            ("0", t("Original")),
            ("6", t("2160p (4K)")),
            ("3", t("1440p")),
            ("1", t("1080p")),
            ("4", t("900p")),
            ("2", t("720p")),
            ("5", t("480p")),
        ],
        config.rec_video_max_res.to_string(),
        |c, value| c.rec_video_max_res = value.parse().unwrap_or(0),
    );
    vec![
        section(
            t("Save Location"),
            vec![
                setting_row(
                    "video-folder",
                    t("Recordings folder"),
                    Control::Folder(Field::VideoFolder),
                ),
                setting_row(
                    "filename-pattern",
                    t("Filename pattern"),
                    Control::Entry(Field::FilenamePattern),
                )
                .hint(t("Use {Date} and {Time} placeholders")),
                flag_row(
                    "remember-folder",
                    t("Remember last export folder"),
                    config.rec_remember_export_folder,
                    |c, on| c.rec_remember_export_folder = on,
                ),
            ],
        )
        .hint(t("Choose where recordings go and what they are called.")),
        section(
            t("Recording"),
            vec![
                flag_row(
                    "recording-controls",
                    t("Show recording controls"),
                    config.rec_controls,
                    |c, on| c.rec_controls = on,
                )
                .hint(t(
                    "Display controls for stopping and managing an active recording.",
                )),
                flag_row(
                    "recording-hidpi",
                    t("Record at display scale resolution"),
                    config.rec_hidpi,
                    |c, on| c.rec_hidpi = on,
                )
                .hint(t("Use the display's HiDPI resolution when available.")),
                flag_row(
                    "recording-dnd",
                    t("Do Not Disturb while recording"),
                    config.rec_notifications && !desktop.portal_only,
                    |c, on| c.rec_notifications = on,
                )
                .hint(if desktop.portal_only {
                    t("Desktop notification settings are managed outside Flatpak.")
                } else {
                    t("Suppress desktop notifications until recording ends.")
                })
                .enabled(!desktop.portal_only),
                flag_row(
                    "recording-countdown",
                    t("Show countdown"),
                    config.rec_countdown,
                    |c, on| c.rec_countdown = on,
                )
                .hint(t("Show a short countdown before recording starts.")),
            ],
        )
        .hint(t("What happens while you record.")),
        section(
            t("Video"),
            vec![
                setting_row(
                    "video-resolution",
                    t("Maximum resolution"),
                    Control::Select(resolution),
                ),
                setting_row(
                    "video-fps",
                    t("Frame rate"),
                    Control::Segments(choices(
                        [
                            ("0", t("24 FPS")),
                            ("1", t("30 FPS")),
                            ("2", t("50 FPS")),
                            ("3", t("60 FPS")),
                        ],
                        config.rec_video_fps.to_string(),
                        |c, value| c.rec_video_fps = value.parse().unwrap_or(1),
                    )),
                ),
                setting_row(
                    "video-quality",
                    t("Recording quality"),
                    Control::Segments(choices(
                        [("0", t("Balanced")), ("1", t("High")), ("2", t("Ultra"))],
                        config.rec_video_quality.to_string(),
                        |c, value| c.rec_video_quality = value.parse().unwrap_or(1),
                    )),
                ),
                flag_row(
                    "video-mono",
                    t("Record audio in mono"),
                    config.rec_video_mono,
                    |c, on| c.rec_video_mono = on,
                )
                .hint(t("Combine recorded audio channels into a single channel.")),
            ],
        ),
    ]
}

fn screenshots(config: &AppConfig) -> Vec<Section> {
    let timer = choices(
        [
            ("0", t("Off")),
            ("1", t("1 Second")),
            ("3", t("3 Seconds")),
            ("5", t("5 Seconds")),
            ("10", t("10 Seconds")),
        ],
        config.screenshot_timer_interval.to_string(),
        |c, value| c.screenshot_timer_interval = value.parse().unwrap_or(5),
    );
    vec![
        section(
            t("Export"),
            vec![
                setting_row(
                    "screenshot-folder",
                    t("Save location"),
                    Control::Folder(Field::ScreenshotFolder),
                ),
                setting_row(
                    "screenshot-format",
                    t("File format"),
                    Control::Segments(choices(
                        ["PNG", "JPEG", "WebP"].map(|format| (format, t(format))),
                        config.screenshot_format.clone(),
                        |c, value| c.screenshot_format = value.to_string(),
                    )),
                ),
                setting_row(
                    "clipboard-mode",
                    t("Clipboard copy behavior"),
                    Control::Radios(choices(
                        [
                            ("File & Image (default)", t("File & Image (default)")),
                            ("Image Only", t("Image Only")),
                            ("File Path Only", t("File Path Only")),
                        ],
                        config.adv_clipboard_mode.clone(),
                        |c, value| c.adv_clipboard_mode = value.to_string(),
                    )),
                )
                .hint(t(
                    "Choose whether screenshots copy as an image, a file URI, or both.",
                )),
            ],
        )
        .hint(t("Choose where screenshots go and how they are copied.")),
        section(
            t("Advanced"),
            vec![
                setting_row(
                    "self-timer",
                    t("Self-Timer interval"),
                    Control::Select(timer),
                ),
                flag_row(
                    "show-pointer",
                    t("Include pointer when available"),
                    config.screenshot_show_cursor,
                    |c, on| c.screenshot_show_cursor = on,
                )
                .hint(t(
                    "ApexShot includes the pointer only when the current capture flow provides cursor data.",
                )),
            ],
        ),
    ]
}

fn annotate(config: &AppConfig) -> Vec<Section> {
    vec![
        section(
            t("Drawing Tools"),
            vec![
                flag_row(
                    "inverse-arrow",
                    t("Inverse arrow direction"),
                    config.annotate_inverse_arrow,
                    |c, on| c.annotate_inverse_arrow = on,
                ),
                flag_row(
                    "smooth-drawing",
                    t("Smooth drawing"),
                    config.annotate_smooth_drawing,
                    |c, on| c.annotate_smooth_drawing = on,
                ),
                flag_row(
                    "object-shadow",
                    t("Draw shadow on objects"),
                    config.annotate_draw_shadow,
                    |c, on| c.annotate_draw_shadow = on,
                ),
            ],
        )
        .hint(t("How the annotation tools draw.")),
        section(
            t("Canvas & Interface"),
            vec![
                flag_row(
                    "auto-expand",
                    t("Automatically expand canvas"),
                    config.annotate_auto_expand,
                    |c, on| c.annotate_auto_expand = on,
                ),
                flag_row(
                    "color-names",
                    t("Show color names (Accessibility)"),
                    config.annotate_show_color_names,
                    |c, on| c.annotate_show_color_names = on,
                ),
            ],
        ),
        section(
            t("Window"),
            vec![flag_row(
                "always-on-top",
                t("Always on top"),
                config.annotate_always_on_top,
                |c, on| c.annotate_always_on_top = on,
            )],
        ),
        section(
            t("Export"),
            vec![
                flag_row(
                    "close-after-export",
                    t("Close the editor after a successful export"),
                    config.annotate_close_after_export,
                    |c, on| c.annotate_close_after_export = on,
                ),
                flag_row(
                    "overwrite-original",
                    t("Overwrite the opened image instead of saving a copy"),
                    config.annotate_overwrite_original_image,
                    |c, on| c.annotate_overwrite_original_image = on,
                ),
            ],
        ),
    ]
}

fn advanced(config: &AppConfig) -> Vec<Section> {
    let language = choices(
        [
            ("eng", t("English")),
            ("spa", t("Spanish")),
            ("fra", t("French")),
            ("deu", t("German")),
            ("ita", t("Italian")),
            ("por", t("Portuguese")),
            ("chi_sim", t("Chinese (Simplified)")),
            ("jpn", t("Japanese")),
            ("rus", t("Russian")),
        ],
        config.adv_ocr_language.clone(),
        |c, value| c.adv_ocr_language = value.to_string(),
    );
    vec![
        section(
            t("File Naming"),
            vec![setting_row("filename-format", t("Filename format"), Control::Note)
                .hint(t("ApexShot-YYYY-MM-DD_HH-MM-SS.png"))],
        ),
        section(
            t("Text Recognition (OCR)"),
            vec![setting_row(
                "ocr-language",
                t("Primary language"),
                Control::Select(language),
            )],
        )
        .hint(t("The language ApexShot reads text in.")),
        section(
            t("Screenshot names"),
            vec![
                flag_row(
                    "auto-name",
                    t("Name screenshots automatically"),
                    config.organizer_auto_name,
                    |c, on| c.organizer_auto_name = on,
                )
                .hint(t(
                    "Names come from the window title and on-screen text, on this computer. Private windows and explicit content get a dated name.",
                )),
                setting_row(
                    "name-style",
                    t("Name style"),
                    Control::Segments(choices(
                        [
                            ("clean", t("Title")),
                            ("dated", t("Date and title")),
                            ("by_app", t("App and title")),
                        ],
                        config.organizer_name_style.clone(),
                        |c, value| c.organizer_name_style = value.to_string(),
                    )),
                ),
            ],
        ),
        section(
            t("Privacy"),
            vec![flag_row(
                "telemetry",
                t("Share anonymous usage statistics"),
                config.telemetry_enabled,
                |c, on| c.telemetry_enabled = on,
            )
            .hint(t(
                "Daily heartbeat: app version, distro, desktop, and coarse feature counts. The update window also reports each update download (version and size). No screenshots or personal data. Override with APEXSHOT_TELEMETRY=0.",
            ))],
        ),
    ]
}
