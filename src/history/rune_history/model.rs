//! What History lists: captures on disk, saved edits and Cloud uploads, what
//! each can do, and how they are grouped by date.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::Datelike;

use crate::cloud::listing::CloudUpload;
use crate::history::edits_page::{EditEntry, EditsKind};
use crate::history::scan::{CaptureEntry, MediaKind};
use crate::i18n::{t, tfmt};
use crate::rune_ui::Glyph;

/// The sidebar's libraries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Section {
    Screenshots,
    Recordings,
    MotionEdits,
    VideoEdits,
    Cloud,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Screenshots,
        Self::Recordings,
        Self::MotionEdits,
        Self::VideoEdits,
        Self::Cloud,
    ];

    pub fn title(self) -> String {
        match self {
            Self::Screenshots => t("Screenshots"),
            Self::Recordings => t("Recordings"),
            Self::MotionEdits => t("Motion Edits"),
            Self::VideoEdits => t("Video Edits"),
            Self::Cloud => t("Cloud"),
        }
    }

    pub fn icon(self) -> Glyph {
        match self {
            Self::Screenshots => Glyph::Camera,
            Self::Recordings => Glyph::Video,
            Self::MotionEdits => Glyph::Spline,
            Self::VideoEdits => Glyph::Clapperboard,
            Self::Cloud => Glyph::Cloud,
        }
    }

    pub fn search_placeholder(self) -> String {
        match self {
            Self::Screenshots => t("Search screenshots"),
            Self::Recordings => t("Search recordings"),
            Self::MotionEdits => t("Search motion edits"),
            Self::VideoEdits => t("Search video edits"),
            Self::Cloud => t("Search isn't available for Cloud"),
        }
    }

    /// The title and explanation when there is nothing to show.
    pub fn empty(self) -> (String, String) {
        match self {
            Self::Screenshots => (
                t("No screenshots yet"),
                t("Captures you take will show up here."),
            ),
            Self::Recordings => (
                t("No recordings yet"),
                t("Screen recordings you make will show up here."),
            ),
            Self::MotionEdits => (
                t("No motion edits yet"),
                t("Motion edits you make will show up here."),
            ),
            Self::VideoEdits => (
                t("No video edits yet"),
                t("Video edits you make will show up here."),
            ),
            Self::Cloud => (
                t("You have not uploaded anything to ApexShot Cloud yet."),
                t("Everything you have uploaded to ApexShot Cloud"),
            ),
        }
    }
}

#[derive(Clone)]
pub(super) enum Source {
    Capture(CaptureEntry),
    /// A saved edit; `source` is the capture it was made from.
    Edit {
        source: CaptureEntry,
        kind: EditsKind,
    },
    Cloud(CloudUpload),
}

#[derive(Clone)]
pub(super) struct Item {
    /// Unique across the window.
    pub key: String,
    pub name: String,
    pub when: Option<SystemTime>,
    pub size: Option<u64>,
    pub source: Source,
}

/// What can be done with an item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Editor,
    Open,
    Copy,
    Reveal,
    Upload,
    Browser,
    CopyLink,
    Delete,
}

impl Action {
    pub fn id(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Open => "open",
            Self::Copy => "copy",
            Self::Reveal => "reveal",
            Self::Upload => "upload",
            Self::Browser => "browser",
            Self::CopyLink => "copy-link",
            Self::Delete => "delete",
        }
    }

    pub fn icon(self) -> Glyph {
        match self {
            Self::Editor => Glyph::SquarePen,
            Self::Open => Glyph::ExternalLink,
            Self::Copy => Glyph::Copy,
            Self::Reveal => Glyph::FolderOpen,
            Self::Upload => Glyph::Upload,
            Self::Browser => Glyph::Globe,
            Self::CopyLink => Glyph::Link,
            Self::Delete => Glyph::Trash2,
        }
    }
}

fn is_mp4(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
}

impl Item {
    pub fn capture(entry: CaptureEntry) -> Self {
        Self {
            key: entry.path.to_string_lossy().into_owned(),
            name: entry.display_name.clone(),
            when: entry.modified,
            size: Some(entry.size_bytes),
            source: Source::Capture(entry),
        }
    }

    pub fn edit(kind: EditsKind, entry: EditEntry) -> Self {
        let source = entry.as_capture();
        let prefix = match kind {
            EditsKind::Motion => "motion",
            EditsKind::Video => "video",
        };
        Self {
            key: format!("{prefix}-edit:{}", entry.source_path.to_string_lossy()),
            name: entry.display_name,
            when: source.modified,
            size: source.modified.map(|_| source.size_bytes),
            source: Source::Edit { source, kind },
        }
    }

    pub fn cloud(upload: CloudUpload) -> Self {
        Self {
            key: format!("cloud:{}", upload.id),
            name: upload.display_name(),
            when: upload.created_at_utc().map(SystemTime::from),
            size: upload
                .size_bytes
                .filter(|bytes| *bytes > 0)
                .map(|bytes| bytes as u64),
            source: Source::Cloud(upload),
        }
    }

    /// The file behind the item, when it is on this computer.
    pub fn file(&self) -> Option<&Path> {
        match &self.source {
            Source::Capture(entry) => Some(&entry.path),
            Source::Edit { source, .. } => Some(&source.path),
            Source::Cloud(_) => None,
        }
    }

    pub fn is_video(&self) -> bool {
        match &self.source {
            Source::Capture(entry) => entry.kind == MediaKind::Video,
            Source::Edit { source, .. } => source.kind == MediaKind::Video,
            Source::Cloud(upload) => upload
                .content_type
                .as_deref()
                .is_some_and(|kind| kind.starts_with("video/")),
        }
    }

    pub fn share_url(&self) -> Option<&str> {
        match &self.source {
            Source::Cloud(upload) => upload
                .share_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty()),
            _ => None,
        }
    }

    /// In the order the panel and the menu list them; the first is the one
    /// drawn as the main button.
    pub fn actions(&self) -> Vec<Action> {
        match &self.source {
            Source::Capture(entry) => {
                let mut actions = Vec::new();
                // The video editor only takes MP4.
                if entry.kind == MediaKind::Image || is_mp4(&entry.path) {
                    actions.push(Action::Editor);
                }
                actions.extend([
                    Action::Open,
                    Action::Copy,
                    Action::Reveal,
                    Action::Upload,
                    Action::Delete,
                ]);
                actions
            }
            Source::Edit { .. } => vec![Action::Editor, Action::Reveal, Action::Delete],
            Source::Cloud(_) => vec![Action::Browser, Action::CopyLink],
        }
    }

    /// What a double-click or Return does, as in the classic window.
    pub fn default_action(&self) -> Action {
        match &self.source {
            Source::Capture(_) => Action::Open,
            Source::Edit { .. } => Action::Editor,
            Source::Cloud(_) => Action::Browser,
        }
    }

    pub fn available(&self, action: Action) -> bool {
        match action {
            Action::Browser | Action::CopyLink => self.share_url().is_some(),
            _ => true,
        }
    }

    pub fn label(&self, action: Action) -> String {
        match action {
            Action::Editor => t("Open in editor"),
            Action::Open => t("Open"),
            Action::Copy => t("Copy"),
            Action::Reveal => t("Show in files"),
            Action::Upload => t("Upload to cloud"),
            Action::Browser => t("Open in browser"),
            Action::CopyLink => t("Copy link"),
            Action::Delete if matches!(self.source, Source::Edit { .. }) => t("Delete edit"),
            Action::Delete => t("Delete"),
        }
    }

    /// Whether the search for `needle`, already lowercased, finds this item.
    /// `hits` are the screenshots whose on-screen text matched.
    pub fn matches(&self, needle: &str, hits: &HashSet<PathBuf>) -> bool {
        needle.is_empty()
            || self.name.to_lowercase().contains(needle)
            || self.file().is_some_and(|path| hits.contains(path))
    }
}

fn month_name(month: u32) -> String {
    match month {
        1 => t("January"),
        2 => t("February"),
        3 => t("March"),
        4 => t("April"),
        5 => t("May"),
        6 => t("June"),
        7 => t("July"),
        8 => t("August"),
        9 => t("September"),
        10 => t("October"),
        11 => t("November"),
        _ => t("December"),
    }
}

/// The heading an item of this date sits under.
pub(super) fn group_title(when: Option<SystemTime>, now: SystemTime) -> String {
    let Some(when) = when else {
        return t("Date unknown");
    };
    let day = |time: SystemTime| chrono::DateTime::<chrono::Local>::from(time).date_naive();
    let date = day(when);
    // A file stamped ahead of the clock reads as new.
    match (day(now) - date).num_days() {
        i64::MIN..=0 => t("Today"),
        1 => t("Yesterday"),
        2..=6 => t("Earlier this week"),
        _ => tfmt(
            "{month} {year}",
            &[
                ("month", &month_name(date.month())),
                ("year", &date.year().to_string()),
            ],
        ),
    }
}

/// Consecutive items under the same heading: the heading and how many.
pub(super) fn groups<'a>(
    items: impl Iterator<Item = &'a Item>,
    now: SystemTime,
) -> Vec<(String, usize)> {
    let mut groups: Vec<(String, usize)> = Vec::new();
    for item in items {
        let title = group_title(item.when, now);
        match groups.last_mut() {
            Some((last, count)) if *last == title => *count += 1,
            _ => groups.push((title, 1)),
        }
    }
    groups
}
