//! What Rune Settings reaches outside its window on Windows: the registry for
//! login startup, the capture shell's settings mirror, pipe and hotkey report,
//! and the update check.
//!
//! The Linux build has its own module of the same name.

use std::sync::Mutex;

use super::actions::{self, SaveState};
use super::rune_settings::{Desktop, Refused, ShortcutHealth};
use super::{shortcuts_status, webcam, windowing};
use crate::config::{load_config, AppConfig};
use crate::rune_ui::Update;
use crate::update::Release;

/// The settings as the window should show them.
pub(super) fn load() -> AppConfig {
    let mut config = load_config().sanitized();
    // Show the real login-startup state.
    if let Ok(enabled) = windowing::autostart_entry_exists() {
        config.start_at_login = enabled;
    }
    config
}

pub(super) fn apply(
    config: &AppConfig,
    state: &mut SaveState,
    edited: &[&'static str],
) -> anyhow::Result<()> {
    let webcam_edits = edited
        .iter()
        .fold(0, |bits, row| bits | webcam::edit_bit(row));
    actions::apply_edited(config, state, webcam_edits).map_err(|error| match error
        .downcast::<actions::StartupRefused>(
    ) {
        Ok(refused) => Refused {
            row: "start-at-login",
            why: refused.to_string(),
        }
        .into(),
        Err(error) => error,
    })
}

/// The capture shell only learns of an account or a license from its mirror.
pub(super) fn account_changed() {
    if let Err(error) = actions::sync_shell_settings_on_start() {
        eprintln!("[settings] Could not synchronize the capture shell: {error:#}");
    }
}

pub(super) fn desktop() -> Desktop {
    Desktop {
        custom_shutter_sound: crate::capture_overlay::supports_custom_shutter_sound(),
        portal_only: false,
        windows: true,
        startup_error: windowing::autostart_entry_exists()
            .err()
            .map(|error| format!("Could not read Windows startup: {error}")),
        presets: crate::video_editor::preset_choices(),
        cameras: Vec::new(),
    }
}

/// Ask the running shell for its capture toolbar.
pub(super) fn quick_capture() -> Option<i32> {
    match windowing::open_quick_capture() {
        Ok(()) => Some(0),
        Err(error) => {
            eprintln!("[settings] Failed to start Quick Capture: {error}");
            Some(1)
        }
    }
}

/// What the shell's hotkey listener says, as the rows show it. None while the
/// listener is paused for a shortcut being recorded.
pub(super) fn shortcut_health(config: &AppConfig) -> Option<ShortcutHealth> {
    health(shortcuts_status::read_status(), config)
}

/// Each action the listener reports, its row, the keys it holds in `config`,
/// and the old capture default with its replacement.
fn bindings(
    config: &AppConfig,
) -> Vec<(
    &'static str,
    &'static str,
    &str,
    Option<(&'static str, &'static str)>,
)> {
    vec![
        (
            "quick_capture",
            "shortcut-quick-capture",
            config.shortcut_capture_menu.as_str(),
            Some(("Shift+Super+5", "Ctrl+Alt+Shift+M")),
        ),
        #[cfg(windows)]
        (
            "quick_capture_alternate",
            "shortcut-quick-capture-alternate",
            config.shortcut_capture_menu_alternate.as_str(),
            None,
        ),
        (
            "capture_area",
            "shortcut-capture-area",
            config.shortcut_capture_area.as_str(),
            Some(("Shift+Super+4", "Ctrl+Alt+Shift+A")),
        ),
        (
            "capture_crosshair",
            "shortcut-crosshair",
            config.shortcut_capture_crosshair.as_str(),
            None,
        ),
        (
            "capture_previous_area",
            "shortcut-previous-area",
            config.shortcut_capture_previous_area.as_str(),
            None,
        ),
        (
            "capture_fullscreen",
            "shortcut-full-screen",
            config.shortcut_capture_fullscreen.as_str(),
            Some(("Shift+Super+3", "Ctrl+Alt+Shift+F")),
        ),
        (
            "show_last_preview",
            "shortcut-last-preview",
            config.shortcut_show_last_preview.as_str(),
            None,
        ),
        (
            "save_last_capture",
            "shortcut-save-last",
            config.shortcut_save_last_capture.as_str(),
            None,
        ),
        (
            "record_screen",
            "shortcut-record-screen",
            config.shortcut_record_screen.as_str(),
            None,
        ),
        (
            "recording_stop_save",
            "shortcut-stop-recording",
            config.shortcut_recording_stop_save.as_str(),
            None,
        ),
        (
            "recording_pause",
            "shortcut-pause",
            config.shortcut_recording_pause.as_str(),
            None,
        ),
        (
            "recording_restart",
            "shortcut-restart",
            config.shortcut_recording_restart.as_str(),
            None,
        ),
        (
            "recording_marker",
            "shortcut-marker",
            config.shortcut_recording_marker.as_str(),
            None,
        ),
    ]
}

/// The wording is the classic Windows window's.
fn health(status: shortcuts_status::Status, config: &AppConfig) -> Option<ShortcutHealth> {
    use shortcuts_status::Status;
    let notice = |title: &str, detail: &str| ShortcutHealth {
        notice: Some((title.to_string(), detail.to_string())),
        ..ShortcutHealth::default()
    };
    let reported = match status {
        Status::Paused => return None,
        Status::Offline => {
            return Some(notice(
                "Shortcuts are offline",
                "Start the ApexShot capture app to enable them.",
            ))
        }
        Status::Unavailable(error) => return Some(notice("Shortcuts are unavailable", &error)),
        Status::Active(issues) => issues,
    };
    let mut health = ShortcutHealth::default();
    for (action, row, keys, default) in bindings(config) {
        let Some(issue) = reported.iter().find(|issue| {
            issue.action == action && issue.binding.eq_ignore_ascii_case(keys.trim())
        }) else {
            continue;
        };
        health.issues.push((
            row,
            shortcuts_status::short_reason(&issue.reason).to_string(),
        ));
        if let Some(new) =
            default.and_then(|(old, new)| shortcuts_status::legacy_replacement(keys, old, new))
        {
            health.replacements.push((row, new));
        }
    }
    if !health.issues.is_empty() {
        let title = match health.issues.len() {
            1 => "1 shortcut needs attention".to_string(),
            count => format!("{count} shortcuts need attention"),
        };
        health.notice = Some((
            title,
            "Choose another shortcut in the highlighted rows.".to_string(),
        ));
    }
    Some(health)
}

/// DirectShow opens each camera to name it, about a second apiece.
pub(super) fn cameras() -> Vec<String> {
    webcam::camera_devices()
}

/// The release the card on screen offers.
static OFFERED: Mutex<Option<Release>> = Mutex::new(None);

pub(super) fn update() -> Option<Update> {
    let release = crate::update::cached_release().or_else(crate::update::check)?;
    if crate::update::prompt_is_snoozed(&release.version) {
        return None;
    }
    let offer = Update {
        version: release.version.clone(),
        notes: release.release_url.clone(),
        install,
        snooze: crate::update::snooze,
    };
    *OFFERED.lock().unwrap_or_else(|error| error.into_inner()) = Some(release);
    Some(offer)
}

fn install(version: &str) {
    let offered = OFFERED.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(release) = offered
        .as_ref()
        .filter(|release| release.version == version)
    {
        crate::update_ui::open_update_window(release);
    }
}

/// Open History, a program of its own here, on its Cloud page.
pub(super) fn open_uploads() -> std::io::Result<()> {
    let executable = std::env::var_os("APEXSHOT_HISTORY")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .map(|path| path.with_file_name("apexshot-history.exe"))
                .unwrap_or_else(|_| "apexshot-history.exe".into())
        });
    crate::utils::hidden_command(executable)
        .arg("--cloud")
        .spawn()
        .map(|_| ())
}

/// Before the window opens: an update has to know to close it.
pub(super) fn opened() {
    if let Err(error) = actions::sync_shell_settings_on_start() {
        eprintln!("[settings] Could not synchronize the capture shell: {error:#}");
    }
    crate::update::open_windows::register_settings();
}

/// Only the Linux installer asks to hear that a window drew.
pub(super) fn ready() {}

pub(super) fn closed() {
    crate::update::open_windows::unregister();
}

/// How a save applies in tests. The registry and the shell's files are left
/// alone, and nothing follows a Windows save.
#[cfg(test)]
pub(super) fn test_apply(
    config: &AppConfig,
    state: &mut SaveState,
    persist: fn(&AppConfig) -> anyhow::Result<()>,
) -> anyhow::Result<(bool, bool, bool)> {
    persist(config)?;
    state.applied = config.clone();
    Ok((false, false, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shortcuts_status::{Issue, Status};

    fn issue(action: &str, binding: &str) -> Issue {
        Issue {
            action: action.into(),
            binding: binding.into(),
            reason: "Already in use or reserved by Windows".into(),
        }
    }

    #[test]
    fn a_report_lands_on_the_row_that_still_holds_those_keys() {
        let config = AppConfig {
            shortcut_capture_area: "Shift+Super+4".into(),
            shortcut_record_screen: "Ctrl+Alt+R".into(),
            ..AppConfig::default()
        };
        let health = health(
            Status::Active(vec![
                issue("capture_area", "Shift+Super+4"),
                // Changed since the listener looked.
                issue("record_screen", "Ctrl+Alt+V"),
            ]),
            &config,
        )
        .unwrap();
        assert_eq!(
            health.issues,
            [(
                "shortcut-capture-area",
                "Already in use or reserved".to_string()
            )]
        );
        assert_eq!(
            health.replacements,
            [("shortcut-capture-area", "Ctrl+Alt+Shift+A")]
        );
        assert_eq!(health.notice.unwrap().0, "1 shortcut needs attention");
    }

    #[test]
    fn a_paused_listener_keeps_what_was_said_and_a_silent_one_is_offline() {
        let config = AppConfig::default();
        assert!(health(Status::Paused, &config).is_none());
        assert_eq!(
            health(Status::Offline, &config).unwrap().notice.unwrap().0,
            "Shortcuts are offline"
        );
        assert_eq!(
            health(Status::Active(Vec::new()), &config).unwrap(),
            ShortcutHealth::default()
        );
    }
}
