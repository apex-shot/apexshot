//! What Rune History reaches outside its window on Linux: the daemon, the
//! Connect link and what lists where.
//!
//! The Windows build has its own module of the same name.

use std::path::Path;

use super::edits::EditsKind;
use super::scan::CaptureEntry;
use crate::i18n::t;
use crate::rune_ui::Update;

/// What the Recordings page keeps of the folder's videos.
pub(super) fn recordings(videos: Vec<CaptureEntry>) -> Vec<CaptureEntry> {
    videos
}

/// Exported videos that list beside the saved Motion edits.
pub(super) fn motion_exports() -> Vec<CaptureEntry> {
    Vec::new()
}

pub(super) fn motion_edits_empty() -> String {
    t("Motion edits you make will show up here.")
}

/// Remove a saved edit, keeping the file it was made from.
pub(super) fn delete_edit(kind: EditsKind, source: &Path) {
    kind.delete_project(source);
}

/// Open Settings on the Cloud page with sign-in under way.
pub(super) fn connect() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .arg("apexshot://cloud/connect")
        .spawn()
        .map(|_| ())
}

/// Not offered in this window yet.
pub(super) fn update() -> Option<Update> {
    None
}

/// Before the window opens: the daemon has to be there to take captures.
pub(super) fn opened() {
    let _ = crate::daemon::start_daemon_subprocess();
}
