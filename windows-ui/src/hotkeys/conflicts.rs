//! Whether a key combination is already taken by another ApexShot action.

use crate::config::AppConfig;

#[path = "../../../src/hotkeys/combo.rs"]
mod combo;
pub(crate) use combo::Combo;

/// The binding of the action that already holds `combo`, among those the
/// capture shell registers. The recorder names it by its row.
pub(crate) fn apexshot_owner(config: &AppConfig, combo: &Combo) -> Option<String> {
    [
        &config.shortcut_capture_menu,
        #[cfg(windows)]
        &config.shortcut_capture_menu_alternate,
        &config.shortcut_capture_area,
        &config.shortcut_capture_crosshair,
        &config.shortcut_capture_previous_area,
        &config.shortcut_capture_fullscreen,
        &config.shortcut_show_last_preview,
        &config.shortcut_save_last_capture,
        &config.shortcut_record_screen,
        &config.shortcut_recording_stop_save,
        &config.shortcut_recording_pause,
        &config.shortcut_recording_restart,
        &config.shortcut_recording_marker,
    ]
    .into_iter()
    .find(|keys| Combo::parse(keys).as_ref() == Some(combo))
    .cloned()
}

/// Windows does not list other programs' shortcuts. The shell reports the ones
/// it could not register, which the page shows.
pub(crate) fn desktop_bindings() -> Vec<(Combo, String)> {
    Vec::new()
}
