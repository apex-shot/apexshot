//! Windows video-editor entry point.
//!
//! The editor itself is the shared Linux source compiled through
//! `crate::recording::editor`; this module only maps the launch arguments and
//! the History and Settings listings onto that shared API.

use crate::i18n::t;
use std::ffi::OsString;
use std::path::PathBuf;

/// Open the Windows video editor, optionally with a recording to edit.
pub fn show_video_editor_window(initial: Option<PathBuf>) -> anyhow::Result<()> {
    match initial {
        Some(path) => crate::recording::editor::open_recording_editor(path),
        None => crate::recording::editor::open_empty_recording_editor(),
    }
}

/// One saved edit list, as the History window sees it.
pub(crate) struct SavedEdit {
    pub name: String,
    pub source_path: PathBuf,
}

/// Every saved edit whose recording is still on disk, newest edit first.
pub(crate) fn saved_edits() -> Vec<SavedEdit> {
    crate::recording::editor::project::list_projects()
        .into_iter()
        .map(|file| SavedEdit {
            name: file.display_name(),
            source_path: file.source_path,
        })
        .collect()
}

/// The preset choices a settings page lists: the built-in opening look under
/// an empty id, then every saved preset by its own id and name.
pub(crate) fn preset_choices() -> Vec<(String, String)> {
    let mut choices = vec![(String::new(), t("Built-in defaults"))];
    choices.extend(
        crate::recording::editor::presets::list()
            .into_iter()
            .map(|preset| (preset.id, preset.name)),
    );
    choices
}

/// The first non-option argument is the recording path, matching the shared
/// `video-editor [path]` command shape.
pub fn initial_video_from_args(args: impl IntoIterator<Item = OsString>) -> Option<PathBuf> {
    args.into_iter()
        .find(|arg| !arg.to_string_lossy().starts_with('-'))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::initial_video_from_args;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn first_non_option_argument_is_the_initial_video() {
        assert_eq!(
            initial_video_from_args([
                OsString::from("--debug"),
                OsString::from(r"C:\Videos\recording.mp4"),
            ]),
            Some(PathBuf::from(r"C:\Videos\recording.mp4"))
        );
    }

    #[test]
    fn launching_without_a_path_opens_an_empty_shell() {
        assert_eq!(initial_video_from_args(Vec::<OsString>::new()), None);
        assert_eq!(initial_video_from_args([OsString::from("--verbose")]), None);
    }
}
