//! What Rune History reaches outside its window on Windows: Settings for the
//! Connect link, the Motion export ledger, the updater's open-window list and
//! the update check.
//!
//! The Linux build has its own module of the same name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::edits::EditsKind;
use super::scan::CaptureEntry;
use crate::i18n::t;
use crate::rune_ui::Update;
use crate::update::Release;

/// What the Recordings page keeps of the folder's videos: Motion exports list
/// under Motion Edits instead.
pub(super) fn recordings(videos: Vec<CaptureEntry>) -> Vec<CaptureEntry> {
    super::motion_exports::without_motion_exports(videos)
}

/// Exported videos that list beside the saved Motion edits.
pub(super) fn motion_exports() -> Vec<CaptureEntry> {
    super::motion_exports::list_exports()
}

pub(super) fn motion_edits_empty() -> String {
    t("Motion edits you make and Motion videos you export will show up here.")
}

/// Remove a saved edit, keeping the file it was made from.
pub(super) fn delete_edit(kind: EditsKind, source: &Path) {
    kind.delete_project(source);
    // A video edit saved by an earlier build has to go too, or it lists again.
    if kind == EditsKind::Video {
        if let Some(earlier) = earlier_video_project(source) {
            let _ = std::fs::remove_file(earlier);
        }
    }
}

/// Earlier builds kept video edits in a folder of their own, under the same
/// file name.
fn earlier_video_project(source: &Path) -> Option<PathBuf> {
    let project = crate::recording::editor::project::project_path_for_video(source);
    let folder = project.parent()?.with_file_name("video-projects-windows");
    Some(folder.join(project.file_name()?))
}

/// Open Settings, a program of its own here, on the Cloud page with sign-in
/// under way.
pub(super) fn connect() -> std::io::Result<()> {
    let executable = settings_executable(
        std::env::var_os("APEXSHOT_SETTINGS"),
        std::env::current_exe().ok(),
    );
    crate::utils::hidden_command(executable)
        .arg("apexshot://cloud/connect")
        .spawn()
        .map(|_| ())
}

/// The override, else Settings beside this program, else the one on `PATH`.
fn settings_executable(chosen: Option<OsString>, current: Option<PathBuf>) -> PathBuf {
    chosen
        .map(PathBuf::from)
        .or_else(|| {
            current
                .map(|path| path.with_file_name("apexshot-settings.exe"))
                .filter(|sibling| sibling.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("apexshot-settings.exe"))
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

/// Before the window opens: an update has to know to close it.
pub(super) fn opened() {
    crate::update::open_windows::register_history();
    // Closing the window ends the process without returning from `run`, so
    // the record is dropped on the way out.
    rune::fast_exit(crate::update::open_windows::unregister);
}

#[cfg(test)]
mod tests {
    use super::super::scan::MediaKind;
    use super::*;

    #[test]
    fn connect_starts_the_chosen_settings_or_the_one_beside_history() {
        let folder =
            std::env::temp_dir().join(format!("apexshot-history-connect-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let history = folder.join("apexshot-history.exe");
        let settings = folder.join("apexshot-settings.exe");

        assert_eq!(
            settings_executable(None, Some(history.clone())),
            PathBuf::from("apexshot-settings.exe"),
            "nothing beside this program"
        );
        std::fs::write(&settings, b"").unwrap();
        assert_eq!(settings_executable(None, Some(history.clone())), settings);
        assert_eq!(
            settings_executable(Some("other.exe".into()), Some(history)),
            PathBuf::from("other.exe")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn motion_exports_stay_out_of_recordings() {
        let video = |name: &str| CaptureEntry {
            path: PathBuf::from(format!("C:/Videos/{name}")),
            display_name: name.to_string(),
            modified: None,
            size_bytes: 1,
            kind: MediaKind::Video,
        };
        let kept = recordings(vec![video("shot Motion.mp4"), video("Recording.mp4")]);
        assert_eq!(kept, [video("Recording.mp4")]);
    }

    #[test]
    fn an_earlier_video_edit_sits_beside_the_current_folder_under_the_same_name() {
        let source = Path::new("C:/Videos/clip.mp4");
        let current = crate::recording::editor::project::project_path_for_video(source);
        let earlier = earlier_video_project(source).unwrap();
        assert_eq!(earlier.file_name(), current.file_name());
        assert_eq!(
            earlier.parent().unwrap(),
            current
                .parent()
                .unwrap()
                .with_file_name("video-projects-windows")
        );
    }
}
