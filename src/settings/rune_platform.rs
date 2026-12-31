//! What Rune Settings reaches outside its window on Linux: the settings file
//! and what follows a save, the capture command and login startup.
//!
//! The Windows build has its own module of the same name.

use super::actions::{self, SaveState};
use super::rune_settings::{Desktop, ShortcutHealth};
use crate::config::{load_config, AppConfig};
use crate::rune_ui::Update;

/// The settings as the window should show them.
pub(super) fn load() -> AppConfig {
    let mut config = load_config().sanitized();
    // Show the real login-startup state: a packaged install starts from its
    // system entry whatever the saved setting says.
    config.start_at_login = super::windowing::effective_start_at_login(config.start_at_login);
    if crate::app_identity::portal_only() {
        config.rec_notifications = false;
    }
    config
}

pub(super) fn apply(
    config: &AppConfig,
    state: &mut SaveState,
    _edited: &[&'static str],
) -> anyhow::Result<()> {
    actions::apply_config(config, state).map(|_| ())
}

/// The daemon reads the account and the license itself.
pub(super) fn account_changed() {}

pub(super) fn desktop() -> Desktop {
    Desktop {
        custom_shutter_sound: crate::capture_overlay::supports_custom_shutter_sound(),
        portal_only: crate::app_identity::portal_only(),
        ..Desktop::default()
    }
}

/// Run the capture menu to its end and report its exit code.
pub(super) fn quick_capture() -> Option<i32> {
    match super::spawn_quick_capture() {
        Ok(exit) => exit.recv().ok().flatten(),
        Err(error) => {
            eprintln!("[settings] Failed to start Quick Capture: {error}");
            None
        }
    }
}

/// The desktop owns the hotkeys and says nothing about them.
pub(super) fn shortcut_health(_: &AppConfig) -> Option<ShortcutHealth> {
    None
}

/// Recordings pick their camera in the capture overlay.
pub(super) fn cameras() -> Vec<String> {
    Vec::new()
}

/// Not offered in this window yet.
pub(super) fn update() -> Option<Update> {
    None
}

/// Open History on its Cloud page.
pub(super) fn open_uploads() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .args(["history", "--cloud"])
        .spawn()
        .map(|_| ())
}

/// Before the window opens: the daemon has to be there to take captures.
pub(super) fn opened() {
    let _ = crate::daemon::start_daemon_subprocess();
}

/// The window has drawn.
pub(super) fn ready() {
    crate::launch_telemetry::report_rune_window_shown(
        crate::launch_telemetry::LaunchWindow::Settings,
    );
}

pub(super) fn closed() {}

/// How a save applies in tests: the real rules with a stand-in disk. Returns
/// whether hotkeys, login startup and the daemon had to follow.
#[cfg(test)]
pub(super) fn test_apply(
    config: &AppConfig,
    state: &mut SaveState,
    persist: fn(&AppConfig) -> anyhow::Result<()>,
) -> anyhow::Result<(bool, bool, bool)> {
    let mut followed = (false, false, false);
    actions::persist_and_apply(state, config, persist, |effects, _| {
        followed = (
            effects.sync_hotkeys,
            effects.sync_autostart,
            effects.daemon_affected,
        );
        Ok(())
    })?;
    Ok(followed)
}
