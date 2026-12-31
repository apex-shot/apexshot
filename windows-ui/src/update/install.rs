//! The steps from a downloaded installer to a running one, shared by both
//! update windows: hold for a busy export, close the open windows through
//! their own close handlers, start the installer and reopen those windows.

use std::io;
use std::path::Path;
use std::time::Duration;

use crate::i18n::tfmt;

use super::open_windows::{self, OpenWindow};

/// How long the closed windows get to save and exit before the install is
/// called off.
const CLOSE_WAIT_TIMEOUT: Duration = Duration::from_secs(8);

/// Arguments for an in-place upgrade. The user accepted the licence and chose
/// the install options on the first install, so the update shows only the
/// installer's progress window: no wizard pages, no message boxes, and no
/// reboot. `/CLOSEAPPLICATIONS` lets Restart Manager close the tray shell
/// without a prompt; the installer starts it again when it finishes.
const INSTALLER_ARGS: [&str; 5] = [
    "/SILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/SP-",
    "/CLOSEAPPLICATIONS",
];

/// What the steps reach outside the update window.
#[derive(Clone, Copy)]
pub(crate) struct Effects {
    /// Every open ApexShot window.
    pub open: fn() -> Vec<OpenWindow>,
    /// Ask these windows to close and wait; returns the pids still running.
    pub close: fn(&[OpenWindow]) -> Vec<u32>,
    pub reopen: fn(&[Vec<String>]),
    /// Start the installer and return its pid.
    pub launch: fn(&Path) -> io::Result<u32>,
    /// Reopen the windows once the installer with this pid finishes.
    pub watch: fn(u32, Vec<Vec<String>>),
}

impl Effects {
    pub(crate) fn system() -> Self {
        Self {
            open: open_windows::list,
            close: |open| {
                open_windows::request_close(open);
                let pids: Vec<u32> = open.iter().map(|window| window.pid).collect();
                open_windows::wait_for_close(&pids, CLOSE_WAIT_TIMEOUT)
            },
            reopen: open_windows::reopen,
            launch: launch_installer,
            watch: open_windows::reopen_after_installer,
        }
    }
}

/// What stands between "Install now" and the installer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    /// A window is exporting; closing it would lose the encode.
    Exporting,
    Clear,
    /// These windows have to close first.
    Open(Vec<OpenWindow>),
}

pub(crate) fn gate(effects: &Effects) -> Gate {
    let open = (effects.open)();
    if open_windows::any_busy(&open) {
        Gate::Exporting
    } else if open.is_empty() {
        Gate::Clear
    } else {
        Gate::Open(open)
    }
}

/// A window did not close, so the install waits.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StillOpen;

/// Close `open` and wait for those processes to exit; `Ok` holds what reopens
/// them after the install. A window that stays calls the install off, and
/// those that did close come straight back. Blocks, so run it off the window
/// thread.
pub(crate) fn close_windows(
    effects: &Effects,
    open: &[OpenWindow],
) -> Result<Vec<Vec<String>>, StillOpen> {
    let survivors = (effects.close)(open);
    let closed: Vec<Vec<String>> = open
        .iter()
        .filter(|window| !survivors.contains(&window.pid))
        .map(|window| window.reopen.clone())
        .filter(|reopen| !reopen.is_empty())
        .collect();
    if survivors.is_empty() {
        return Ok(closed);
    }
    (effects.reopen)(&closed);
    Err(StillOpen)
}

/// Start the installer and leave a watcher that brings `reopen` back once it
/// finishes. On `Ok` the caller closes its window so the installer can replace
/// it. An installer that cannot start leaves the old build running, so the
/// windows come straight back and the error is what to show.
pub(crate) fn start_installer(
    effects: &Effects,
    installer: &Path,
    reopen: Vec<Vec<String>>,
) -> Result<(), String> {
    match (effects.launch)(installer) {
        Ok(pid) => {
            (effects.watch)(pid, reopen);
            Ok(())
        }
        Err(error) => {
            (effects.reopen)(&reopen);
            Err(tfmt(
                "Could not start the installer: {error}",
                &[("error", &error.to_string())],
            ))
        }
    }
}

fn launch_installer(path: &Path) -> io::Result<u32> {
    std::process::Command::new(path)
        .args(INSTALLER_ARGS)
        .spawn()
        .map(|child| child.id())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::update::open_windows::WindowKind;

    // The fakes run on the test's own thread, so each test sees only its own.
    thread_local! {
        static OPEN: RefCell<Vec<OpenWindow>> = const { RefCell::new(Vec::new()) };
        static STAYS: Cell<Option<u32>> = const { Cell::new(None) };
        static NO_INSTALLER: Cell<bool> = const { Cell::new(false) };
        static DONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn did(what: String) {
        DONE.with_borrow_mut(|done| done.push(what));
    }

    fn done() -> Vec<String> {
        DONE.with_borrow(Clone::clone)
    }

    fn effects() -> Effects {
        Effects {
            open: || OPEN.with_borrow(Clone::clone),
            close: |open| {
                did(format!("close {}", open.len()));
                STAYS.get().into_iter().collect()
            },
            reopen: |commands| {
                for command in commands {
                    did(format!("reopen {}", command.join(" ")));
                }
            },
            launch: |installer| {
                if NO_INSTALLER.get() {
                    return Err(io::Error::other("no such file"));
                }
                did(format!("launch {}", installer.display()));
                Ok(7)
            },
            watch: |pid, commands| did(format!("watch {pid} {}", commands.len())),
        }
    }

    fn window(pid: u32, reopen: &[&str]) -> OpenWindow {
        OpenWindow {
            pid,
            kind: WindowKind::Settings,
            reopen: reopen.iter().map(|part| part.to_string()).collect(),
            busy: false,
        }
    }

    #[test]
    fn an_exporting_window_holds_the_install() {
        let mut exporting = window(11, &["video.exe"]);
        exporting.busy = true;
        OPEN.set(vec![window(10, &["settings.exe"]), exporting]);
        assert_eq!(gate(&effects()), Gate::Exporting);
        assert!(done().is_empty(), "nothing is closed or started");
    }

    #[test]
    fn only_open_windows_stand_in_the_way() {
        assert_eq!(gate(&effects()), Gate::Clear);
        let open = vec![window(10, &["settings.exe"])];
        OPEN.set(open.clone());
        assert_eq!(gate(&effects()), Gate::Open(open));
    }

    #[test]
    fn closed_windows_are_left_for_the_watcher_to_reopen() {
        let open = [
            window(10, &["edit.exe", "a.png"]),
            window(11, &[]),
            window(12, &["settings.exe"]),
        ];
        let reopen = close_windows(&effects(), &open).expect("all closed");
        assert_eq!(
            reopen,
            [vec!["edit.exe", "a.png"], vec!["settings.exe"]],
            "a window with nothing to reopen is skipped"
        );
        start_installer(&effects(), Path::new("setup.exe"), reopen).expect("the installer starts");
        assert_eq!(done(), ["close 3", "launch setup.exe", "watch 7 2"]);
    }

    #[test]
    fn a_window_that_stays_calls_the_install_off_and_puts_the_rest_back() {
        STAYS.set(Some(11));
        let open = [window(10, &["edit.exe"]), window(11, &["video.exe"])];
        assert_eq!(close_windows(&effects(), &open), Err(StillOpen));
        assert_eq!(done(), ["close 2", "reopen edit.exe"]);
    }

    #[test]
    fn an_installer_that_cannot_start_brings_the_windows_back() {
        NO_INSTALLER.set(true);
        let error = start_installer(
            &effects(),
            Path::new("setup.exe"),
            vec![vec!["settings.exe".to_string()]],
        )
        .expect_err("the installer is missing");
        assert!(error.contains("no such file"), "{error}");
        assert_eq!(done(), ["reopen settings.exe"]);
    }
}
