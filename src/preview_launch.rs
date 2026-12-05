use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    backend::kde_screenshot,
    capture::{show_capture_preview_overlay, show_capture_preview_overlay_on_display},
    capture_overlay::CaptureDisplay,
    utils::clipboard::CardCopy,
};

const PREVIEW_TIMING_ENV: &str = "APEXSHOT_PREVIEW_TIMING";
const PREVIEW_PARENT_START_ENV: &str = "APEXSHOT_PREVIEW_PARENT_START_MS";

/// Set on a preview subprocess that will receive the capture's final path over
/// stdin, and report on stdout when its card was used before that path came.
pub const PREVIEW_RENAMES_ENV: &str = "APEXSHOT_PREVIEW_RENAMES";

/// Set on a preview subprocess that should put the capture's clipboard copy
/// down itself, once its window is focused: `image` or `image-and-file`.
pub const PREVIEW_COPY_ENV: &str = "APEXSHOT_PREVIEW_COPY";

/// A line the preview prints when the card's actions ran before the final path
/// arrived, so the capture keeps the name its card already shows.
pub const PREVIEW_USED_SIGNAL: &str = "apexshot-preview:used";

pub fn should_use_direct_preview_launch() -> bool {
    kde_screenshot::is_kde_wayland_session()
}

pub fn should_use_direct_editor_launch() -> bool {
    false
}

fn unix_epoch_millis_now() -> Option<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis())
}

/// Launch the floating preview in a separate process so it keeps an isolated
/// GTK application context. This preserves GNOME extension tracking and the
/// existing single-instance preview management in the daemon.
pub fn spawn_preview_subprocess(path: &Path) -> std::io::Result<Child> {
    spawn_preview_subprocess_on_display(path, None)
}

pub fn spawn_preview_subprocess_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<Child> {
    spawn_preview_subprocess_on_display_with_copy(path, display, None)
}

/// Like [`spawn_preview_subprocess_on_display`], with the card owning the
/// after-capture clipboard copy.
pub fn spawn_preview_subprocess_on_display_with_copy(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> std::io::Result<Child> {
    preview_command(path, display, copy).spawn()
}

/// Launch the preview with piped stdin/stdout so the daemon can hand it the
/// capture's final path after naming and hear back if its card was used first.
pub fn spawn_preview_subprocess_with_renames_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<Child> {
    spawn_preview_subprocess_with_renames_on_display_and_copy(path, display, None)
}

/// Like [`spawn_preview_subprocess_with_renames_on_display`], with the card
/// owning the after-capture clipboard copy.
pub fn spawn_preview_subprocess_with_renames_on_display_and_copy(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> std::io::Result<Child> {
    let mut command = preview_command(path, display, copy);
    command
        .env(PREVIEW_RENAMES_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command.spawn()
}

fn preview_command(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> Command {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("apexshot"));
    let mut command = Command::new(&exe);
    command.arg("preview").arg(path);

    if let Some(display) = display {
        command
            .env("APEXSHOT_PREVIEW_SCREEN_X", display.x.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_Y", display.y.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_WIDTH", display.width.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_HEIGHT", display.height.to_string());
    }

    if let Some(copy) = copy {
        command.env(PREVIEW_COPY_ENV, copy.to_env_value());
    }

    if std::env::var_os(PREVIEW_TIMING_ENV).is_some() {
        if let Some(start_ms) = unix_epoch_millis_now() {
            command.env(PREVIEW_PARENT_START_ENV, start_ms.to_string());
        }
    }

    command
}

/// Best-effort fallback if the preview subprocess cannot be started.
pub fn show_preview_direct(path: PathBuf) {
    if let Err(e) = show_capture_preview_overlay(path) {
        eprintln!("Warning: Failed to show capture preview overlay: {}", e);
    }
}

pub fn show_preview_direct_on_display(path: PathBuf, display: Option<CaptureDisplay>) {
    if let Err(e) = show_capture_preview_overlay_on_display(path, display) {
        eprintln!("Warning: Failed to show capture preview overlay: {}", e);
    }
}

pub fn launch_preview(path: &Path) -> std::io::Result<()> {
    if should_use_direct_preview_launch() {
        show_preview_direct(path.to_path_buf());
        Ok(())
    } else {
        spawn_preview_subprocess(path).map(|_| ())
    }
}

pub fn launch_preview_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<()> {
    if should_use_direct_preview_launch() {
        show_preview_direct_on_display(path.to_path_buf(), display);
        Ok(())
    } else {
        spawn_preview_subprocess_on_display(path, display).map(|_| ())
    }
}
