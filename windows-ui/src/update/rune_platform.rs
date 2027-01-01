//! What the Rune update card reaches outside its window on Windows: the release
//! the check found, the installer's download, and the install steps the GTK
//! window also takes.
//!
//! The Linux build has its own module for this, `rune_cards/update_platform.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::i18n::t;

pub(crate) use super::download;
pub(crate) use super::install::{close_windows, gate, start_installer, Effects, Gate, StillOpen};
pub(crate) use super::open_windows;
pub(crate) use super::Release;

/// The release on offer, as the card reads it.
pub(crate) struct UpdateInfo {
    pub version: String,
    /// Empty when the release has no page.
    pub release_url: String,
    release: Release,
}

impl From<Release> for UpdateInfo {
    fn from(release: Release) -> Self {
        Self {
            version: release.version.clone(),
            release_url: release.release_url.clone().unwrap_or_default(),
            release,
        }
    }
}

impl UpdateInfo {
    /// The installer the release already names; a size of 0 is unknown.
    pub(crate) fn assets(&self) -> SelectedAssets {
        SelectedAssets {
            package: Package {
                name: self.release.asset_name.clone(),
                size: self.release.asset_size.unwrap_or(0),
            },
        }
    }
}

#[derive(Clone)]
pub(crate) struct SelectedAssets {
    pub package: Package,
}

#[derive(Clone)]
pub(crate) struct Package {
    pub name: String,
    pub size: u64,
}

/// The downloaded installer is the only way in.
#[derive(Clone, Copy)]
pub(crate) struct InstallMethod;

#[derive(Clone)]
pub(crate) struct Downloaded {
    pub package: PathBuf,
    pub package_name: String,
}

/// The download's events in the card's words.
pub(crate) enum DownloadEvent {
    Progress {
        received: u64,
        total: Option<u64>,
        bytes_per_second: f64,
    },
    /// Not sent: the download checks itself before it finishes.
    #[allow(dead_code)]
    Verifying,
    Finished(Downloaded),
    Failed(String),
    Cancelled,
}

impl From<download::Event> for DownloadEvent {
    fn from(event: download::Event) -> Self {
        match event {
            download::Event::Progress {
                received,
                total,
                bytes_per_second,
            } => Self::Progress {
                received,
                total,
                bytes_per_second,
            },
            download::Event::Finished(package) => Self::Finished(Downloaded {
                package_name: package
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                package,
            }),
            download::Event::Failed(why) => Self::Failed(why),
            download::Event::Cancelled => Self::Cancelled,
        }
    }
}

/// What the window asks of the rest of the app.
#[derive(Clone, Copy)]
pub(crate) struct Services {
    /// Download, reporting each event until the last.
    pub download: fn(Release, Arc<AtomicBool>, &mut dyn FnMut(DownloadEvent)),
    pub size: fn(&Path) -> u64,
    /// The install does not wait for recordings.
    pub recording: fn() -> bool,
    /// One line per kind of open window.
    pub open_work: fn() -> Vec<String>,
    pub install: Effects,
    pub snooze: fn(&UpdateInfo),
    /// Open a page; false when no browser could be started.
    pub open: fn(&str) -> bool,
    pub spawn: fn(Box<dyn FnOnce() + Send>),
}

impl Services {
    pub(crate) fn system() -> Self {
        Self {
            download: |release, cancel, report| match download::start(
                &release.asset_url,
                &release.asset_name,
                cancel,
            ) {
                Ok((events, _)) => {
                    while let Ok(event) = events.recv_blocking() {
                        report(event.into());
                    }
                }
                Err(error) => report(DownloadEvent::Failed(error)),
            },
            size: |path| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
            recording: || false,
            open_work: || open_windows::summary(&open_windows::list()),
            install: Effects::system(),
            snooze: |update| crate::update::snooze(&update.version),
            open: |url| crate::utils::open::open_url(url).is_ok(),
            spawn: |job| {
                std::thread::spawn(job);
            },
        }
    }
}

pub(crate) fn download_request(_: &Services, update: &UpdateInfo, _: SelectedAssets) -> Release {
    update.release.clone()
}

/// Whether "Update now" leaves the work to something else and closes.
pub(crate) fn hands_over(_: &InstallMethod) -> bool {
    false
}

pub(crate) fn can_start(_: &InstallMethod, _assets_known: bool) -> bool {
    true
}

/// Why this build cannot update itself.
pub(crate) fn refusal(_: &InstallMethod) -> Option<&str> {
    None
}

/// The install page's title and words: the windows are closing.
pub(crate) fn installing_copy(_version: &str) -> (String, String) {
    (
        t("Preparing to install"),
        t("The installer starts as soon as these windows have saved and closed."),
    )
}
