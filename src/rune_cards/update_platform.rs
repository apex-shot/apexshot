//! What the Rune update card reaches outside its window on Linux: the
//! release's files, the download, the package install and the restart.
//!
//! The Windows build has its own module for this, `update/rune_platform.rs`.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::i18n::{t, tfmt};
pub(super) use crate::update::UpdateInfo;
pub(super) use crate::update_window::download::{
    self, DownloadRequest, Downloaded, Event as DownloadEvent,
};
pub(super) use crate::update_window::install::InstallMethod;
use crate::update_window::install::{self, InstallEvent, InstallRequest, PackageFormat};
use crate::update_window::release;
pub(super) use crate::update_window::release::SelectedAssets;
use crate::update_window::running::{self, RunningWindow};

/// What the window asks of the rest of the app.
#[derive(Clone, Copy)]
pub(super) struct Services {
    /// The files this system needs from a release.
    pub assets: fn(PackageFormat, &str) -> Result<SelectedAssets, String>,
    /// Download, reporting each event until the last.
    pub download: fn(DownloadRequest, Arc<AtomicBool>, &mut dyn FnMut(DownloadEvent)),
    /// Install, reporting each event until the last.
    pub install: fn(InstallRequest, &mut dyn FnMut(InstallEvent)),
    pub size: fn(&Path) -> u64,
    /// Only a GNOME session takes the extension archive.
    pub gnome: fn() -> bool,
    pub recording: fn() -> bool,
    /// One line per kind of open window.
    pub open_work: fn() -> Vec<String>,
    pub windows: fn() -> Vec<RunningWindow>,
    /// Ask the windows to close; returns those still open.
    pub close: fn(&[i32]) -> Vec<i32>,
    pub reopen: fn(Vec<Vec<String>>),
    /// Stop the daemon and start the installed one.
    pub restart: fn(&InstallMethod),
    pub terminal: fn() -> Result<(), String>,
    pub snooze: fn(&UpdateInfo),
    /// Open a page; false when no browser could be started.
    pub open: fn(&str) -> bool,
    pub spawn: fn(Box<dyn FnOnce() + Send>),
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            assets: |format, version| {
                let assets = release::fetch_assets(version).map_err(|error| {
                    tfmt("Could not check the release: {error}", &[("error", &error)])
                })?;
                let fedora = match format {
                    PackageFormat::Rpm => release::host_fedora_version(),
                    _ => None,
                };
                release::select_assets(&assets, format, version, fedora)
                    .map_err(|error| error.message())
            },
            download: |request, cancel, report| match download::start(request, cancel) {
                Ok(events) => {
                    while let Ok(event) = events.recv_blocking() {
                        report(event);
                    }
                }
                Err(error) => report(DownloadEvent::Failed(error)),
            },
            install: |request, report| {
                let events = install::start(request);
                while let Ok(event) = events.recv_blocking() {
                    report(event);
                }
            },
            size: |path| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
            gnome: crate::gnome_extension::is_gnome_session,
            recording: running::recording_active,
            open_work: || running::summary(&running::open_work()),
            windows: running::running_windows,
            close: |pids| {
                for &pid in pids {
                    running::request_graceful_close(pid);
                }
                running::wait_for_windows_to_close(pids, crate::update_window::CLOSE_WAIT_TIMEOUT)
            },
            reopen: crate::update_window::reopen_windows,
            restart,
            terminal: crate::update::launch_update,
            snooze: crate::update::snooze_prompt,
            open: |url| crate::utils::open::open_url(url).is_ok(),
            spawn: |job| {
                std::thread::spawn(job);
            },
        }
    }
}

/// Stop the daemon, wait for it to let go of its name, and start the installed
/// one.
fn restart(method: &InstallMethod) {
    crate::daemon::stop_daemon_via_dbus();
    for _ in 0..install::RESTART_ATTEMPTS {
        std::thread::sleep(install::RESTART_WAIT);
        if !crate::daemon::is_daemon_running() {
            break;
        }
    }
    let result = match method {
        InstallMethod::Flatpak => crate::update_window::spawn_flatpak_daemon(),
        _ => install::spawn_daemon(&crate::update_window::binary_path()),
    };
    if let Err(error) = result {
        eprintln!("[update] Could not restart ApexShot: {error}");
    }
}

pub(super) fn download_request(
    services: &Services,
    _: &UpdateInfo,
    selected: SelectedAssets,
) -> DownloadRequest {
    let extension = selected.extension.filter(|_| (services.gnome)());
    DownloadRequest {
        package: selected.package,
        checksums: selected.checksums,
        extension,
    }
}

/// Whether "Update now" leaves the work to something else and closes.
pub(super) fn hands_over(method: &InstallMethod) -> bool {
    *method == InstallMethod::Terminal
}

pub(super) fn can_start(method: &InstallMethod, assets_known: bool) -> bool {
    match method {
        InstallMethod::Terminal | InstallMethod::Flatpak => true,
        InstallMethod::PackageKit(_) | InstallMethod::Pkexec(_) => assets_known,
        InstallMethod::Unsupported(_) => false,
    }
}

/// Why this build cannot update itself.
pub(super) fn refusal(method: &InstallMethod) -> Option<&str> {
    match method {
        InstallMethod::Unsupported(why) => Some(why),
        _ => None,
    }
}

/// The install page's title and words.
pub(super) fn installing_copy(version: &str) -> (String, String) {
    (
        t("Installing update"),
        tfmt(
            "ApexShot v{version} is being installed. Keep this window open.",
            &[("version", version)],
        ),
    )
}
