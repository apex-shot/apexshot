//! Saved Motion and video edits, as History lists and removes them.

use std::path::PathBuf;

use super::scan::{self, CaptureEntry, MediaKind};
use crate::i18n::t;

/// Which editor's saved edits a page lists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditsKind {
    Motion,
    Video,
}

impl EditsKind {
    /// Every saved project of this kind, newest source first.
    pub(crate) fn list(self) -> Vec<EditEntry> {
        match self {
            Self::Motion => crate::capture::editor::motion_project::list_projects()
                .into_iter()
                .map(|project| EditEntry {
                    source_path: project.source_path.clone(),
                    display_name: project.display_name(),
                    detail: t("Motion edit"),
                })
                .collect(),
            Self::Video => crate::recording::editor::project::list_projects()
                .into_iter()
                .map(|project| EditEntry {
                    source_path: project.source_path.clone(),
                    display_name: project.display_name(),
                    detail: t("Video edit"),
                })
                .collect(),
        }
    }

    /// Remove this project's sidecar, keeping the source file. Returns the
    /// path to the project file so the card can be matched after deletion.
    pub(crate) fn delete_project(self, source_path: &std::path::Path) {
        match self {
            Self::Motion => crate::capture::editor::motion_project::delete_project(source_path),
            Self::Video => crate::recording::editor::project::delete_project(source_path),
        }
    }
}

/// One saved edit, flattened from whichever project type backs the page.
#[derive(Clone)]
pub struct EditEntry {
    /// The capture the edit was authored against.
    pub source_path: PathBuf,
    /// Title for the card, from the project's reserved `title` field.
    pub display_name: String,
    /// Short description of what kind of edit this is, for the tooltip.
    pub detail: String,
}

impl EditEntry {
    /// The source as a `CaptureEntry`, so the existing thumbnail pool and
    /// action plumbing can be reused unchanged.
    pub(crate) fn as_capture(&self) -> CaptureEntry {
        let metadata = std::fs::metadata(&self.source_path).ok();
        let display_name = self
            .source_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        CaptureEntry {
            path: self.source_path.clone(),
            display_name,
            modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
            size_bytes: metadata.as_ref().map(|meta| meta.len()).unwrap_or(0),
            kind: self.source_kind_hint(),
        }
    }

    /// Read off the source's extension.
    pub(super) fn source_kind_hint(&self) -> MediaKind {
        // A video source is an mp4/webm/gif; everything else is a still.
        let extension = self
            .source_path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if scan::VIDEO_EXTENSIONS.contains(&extension.as_str()) {
            MediaKind::Video
        } else {
            MediaKind::Image
        }
    }
}
