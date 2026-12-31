//! The update as a window of its own: what is new, the download, the install
//! and the restart. `update_window` does the checking, downloading and
//! installing, as it does for the GTK window. On Windows the installer takes
//! over once it is downloaded, through the GTK window's own steps.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use rune::{col, row, App, CloseResponse, Cursor, Cx, El, Key, KeyEvent, Titlebar, Tx, Waker};

pub(super) use super::update_platform::Services;
use super::update_platform::{
    self as platform, download, DownloadEvent, Downloaded, InstallMethod, SelectedAssets,
    UpdateInfo,
};
use super::window::{self, Appearance};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::{t, tfmt};
use crate::rune_ui::card::{self, Action, Feature, WIDTH};
use crate::rune_ui::Icon;
use crate::rune_ui::{glyph, styled, Glyph};
#[cfg(not(target_os = "windows"))]
use crate::update_window::install::{self, InstallEvent, InstallRequest};
#[cfg(not(target_os = "windows"))]
use crate::update_window::running::RunningWindow;

/// How often a blocked install looks again.
const LOOK_AGAIN: f64 = 1.0;
const PULSE_FRAME: f64 = 1.0 / 30.0;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Page {
    Available,
    Downloading,
    Ready,
    /// A recording is running, or has just stopped.
    Recording {
        running: bool,
    },
    /// The windows that will close and reopen.
    Work(Vec<String>),
    Installing,
    Done,
    Failed,
}

/// How far a download is.
#[derive(Default)]
pub(super) struct Transfer {
    pub(super) name: String,
    pub(super) status: String,
    pub(super) received: u64,
    pub(super) total: Option<u64>,
    pub(super) rate: f64,
    /// The bar's place; it stays full while the download is checked.
    pub(super) done: f32,
}

enum Message {
    Assets(Result<SelectedAssets, String>),
    Download(u64, DownloadEvent),
    #[cfg(not(target_os = "windows"))]
    Install(InstallEvent),
    #[cfg(not(target_os = "windows"))]
    Closed {
        windows: Vec<RunningWindow>,
        survivors: Vec<i32>,
    },
    #[cfg(not(target_os = "windows"))]
    Restarted,
    /// What reopens the windows that closed, unless one stayed.
    #[cfg(target_os = "windows")]
    Closed(Result<Vec<Vec<String>>, platform::StillOpen>),
    /// The installer is running.
    #[cfg(target_os = "windows")]
    Launched,
    LinkFailed,
    /// A second launch asked for this window.
    Present,
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) services: Services,
    pub(super) update: UpdateInfo,
    pub(super) method: InstallMethod,
    /// The new build can be started from here.
    pub(super) restartable: bool,
    pub(super) page: Page,
    pub(super) assets: Option<SelectedAssets>,
    fetching: bool,
    pub(super) transfer: Transfer,
    pub(super) downloaded: Option<Downloaded>,
    /// Events from an earlier download are ignored.
    generation: u64,
    cancel: Arc<AtomicBool>,
    pub(super) status: String,
    /// `None` while the installer cannot say how far it is.
    pub(super) fraction: Option<f64>,
    pub(super) note: Option<String>,
    pub(super) failure: String,
    /// The failure was a window that would not close, so the download stands.
    retry_to_ready: bool,
    closed_windows: bool,
    /// What reopens the windows this install closed.
    reopen: Vec<Vec<String>>,
    restarting: bool,
    pub(super) link_failed: bool,
    next_look: f64,
    pub(super) now: f64,
    present: Option<async_channel::Receiver<()>>,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
    waker: Option<Waker>,
}

impl State {
    pub(super) fn new(
        update: UpdateInfo,
        method: InstallMethod,
        restartable: bool,
        services: Services,
        appearance: Appearance,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            appearance,
            services,
            update,
            method,
            restartable,
            page: Page::Available,
            assets: None,
            fetching: false,
            transfer: Transfer::default(),
            downloaded: None,
            generation: 0,
            cancel: Arc::default(),
            status: String::new(),
            fraction: None,
            note: None,
            failure: String::new(),
            retry_to_ready: false,
            closed_windows: false,
            reopen: Vec::new(),
            restarting: false,
            link_failed: false,
            next_look: 0.0,
            now: 0.0,
            present: None,
            sender,
            receiver,
            waker: None,
        }
    }

    /// A native package stops every ApexShot process while it installs.
    #[cfg(not(target_os = "windows"))]
    fn native(&self) -> bool {
        matches!(
            self.method,
            InstallMethod::PackageKit(_) | InstallMethod::Pkexec(_)
        )
    }

    /// Run `job` off the window thread; it reports through the function it is
    /// handed.
    fn run(&self, job: impl FnOnce(&mut dyn FnMut(Message)) + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        (self.services.spawn)(Box::new(move || {
            job(&mut |message| {
                if sender.send(message).is_ok() {
                    if let Some(wake) = &waker {
                        wake();
                    }
                }
            });
        }));
    }

    #[cfg(not(target_os = "windows"))]
    fn fetch_assets(&mut self) {
        let (InstallMethod::PackageKit(format) | InstallMethod::Pkexec(format)) = self.method
        else {
            return;
        };
        if std::mem::replace(&mut self.fetching, true) {
            return;
        }
        let fetch = self.services.assets;
        let version = self.update.version.clone();
        self.run(move |report| report(Message::Assets(fetch(format, &version))));
    }

    fn fail(&mut self, why: String) {
        self.failure = why;
        self.page = Page::Failed;
    }

    /// The primary button of the first page, and of the failed one.
    #[cfg(not(target_os = "windows"))]
    fn begin(&mut self) {
        match self.method.clone() {
            InstallMethod::Terminal => {
                if let Err(error) = (self.services.terminal)() {
                    self.fail(error);
                }
            }
            InstallMethod::Unsupported(why) => self.fail(why),
            // The portal both downloads and installs inside the sandbox.
            InstallMethod::Flatpak => self.install(None, None),
            InstallMethod::PackageKit(_) | InstallMethod::Pkexec(_) => {
                if self.assets.is_some() {
                    self.download();
                } else {
                    self.page = Page::Available;
                    self.fetch_assets();
                }
            }
        }
    }

    fn download(&mut self) {
        let Some(selected) = self.assets.clone() else {
            return;
        };
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.generation += 1;
        self.downloaded = None;
        self.transfer = Transfer {
            name: selected.package.name.clone(),
            status: t("Starting..."),
            total: (selected.package.size > 0).then_some(selected.package.size),
            ..Transfer::default()
        };
        self.page = Page::Downloading;

        let request = platform::download_request(&self.services, &self.update, selected);
        let (download, cancel, generation) =
            (self.services.download, self.cancel.clone(), self.generation);
        self.run(move |report| {
            download(request, cancel, &mut |event| {
                report(Message::Download(generation, event));
            });
        });
    }

    /// "Install now": the checks that protect open work, then the install.
    #[cfg(not(target_os = "windows"))]
    fn request_install(&mut self) {
        if self.native() {
            if (self.services.recording)() {
                self.page = Page::Recording { running: true };
                return;
            }
            let work = (self.services.open_work)();
            if !work.is_empty() {
                self.page = Page::Work(work);
                return;
            }
        }
        self.install_download();
    }

    /// Close each window through its own close handlers, so the editors save,
    /// and install once they are gone.
    #[cfg(not(target_os = "windows"))]
    fn close_and_install(&mut self) {
        if self.native() && (self.services.recording)() {
            self.page = Page::Recording { running: true };
            return;
        }
        let windows = if self.native() {
            (self.services.windows)()
        } else {
            Vec::new()
        };
        if windows.is_empty() {
            self.install_download();
            return;
        }
        self.status = t("Saving your work…");
        self.fraction = None;
        self.page = Page::Installing;
        let close = self.services.close;
        let pids: Vec<i32> = windows.iter().map(|window| window.pid).collect();
        self.run(move |report| {
            let survivors = close(&pids);
            report(Message::Closed { windows, survivors });
        });
    }

    #[cfg(not(target_os = "windows"))]
    fn install_download(&mut self) {
        let Some(downloaded) = self.downloaded.clone() else {
            return;
        };
        // The done page only promises to reopen windows this install closed.
        self.closed_windows = !self.reopen.is_empty();
        self.install(Some(downloaded.package), downloaded.extension);
    }

    #[cfg(not(target_os = "windows"))]
    fn install(
        &mut self,
        package: Option<std::path::PathBuf>,
        extension_zip: Option<std::path::PathBuf>,
    ) {
        self.note = None;
        self.status = t("Installing...");
        self.fraction = None;
        self.page = Page::Installing;
        let install = self.services.install;
        let request = InstallRequest {
            method: self.method.clone(),
            package,
            extension_zip,
        };
        self.run(move |report| {
            install(request, &mut |event| report(Message::Install(event)));
        });
    }

    #[cfg(not(target_os = "windows"))]
    fn reopen_closed(&mut self) {
        (self.services.reopen)(std::mem::take(&mut self.reopen));
    }

    /// What closing the window settles, however it is closed.
    fn leave(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        // An install that closed windows owes them back.
        #[cfg(not(target_os = "windows"))]
        if self.page == Page::Done {
            self.reopen_closed();
        }
        // Dismissing the prompt rests this version for a day.
        (self.services.snooze)(&self.update);
    }

    #[cfg(not(target_os = "windows"))]
    fn installed(&mut self, installed: install::Installed) {
        use crate::gnome_extension::ExtensionRefresh;

        let mut notes = Vec::new();
        match installed.extension {
            Some(ExtensionRefresh::UpdatedNeedsRelogin) => notes.push(t(
                "Log out and back in to finish updating the GNOME extension.",
            )),
            Some(ExtensionRefresh::Failed(message)) => notes.push(message),
            _ => {}
        }
        if self.closed_windows {
            notes.push(t("Your windows will reopen with your edits."));
        }
        if notes.is_empty() && !self.restartable {
            notes.push(t("Restart ApexShot to use the new version."));
        }
        self.note = (!notes.is_empty()).then(|| notes.join("\n"));
        self.page = Page::Done;
    }

    fn answered(&mut self, message: Message, tx: &mut Tx) {
        match message {
            Message::Assets(Ok(assets)) => {
                self.fetching = false;
                self.assets = Some(assets);
            }
            Message::Assets(Err(why)) => {
                self.fetching = false;
                self.fail(why);
            }
            Message::Download(generation, event) => {
                if generation != self.generation {
                    return;
                }
                match event {
                    DownloadEvent::Progress {
                        received,
                        total,
                        bytes_per_second,
                    } => {
                        let transfer = &mut self.transfer;
                        transfer.status = t("Downloading...");
                        transfer.received = received;
                        transfer.total = total;
                        transfer.rate = bytes_per_second;
                        if let Some(total) = total.filter(|total| *total > 0) {
                            transfer.done = (received as f64 / total as f64) as f32;
                        }
                    }
                    DownloadEvent::Verifying => {
                        self.transfer.status = t("Verifying download...");
                        self.transfer.rate = 0.0;
                        self.transfer.done = 1.0;
                    }
                    DownloadEvent::Finished(downloaded) => {
                        self.transfer.received = (self.services.size)(&downloaded.package);
                        self.downloaded = Some(downloaded);
                        self.page = Page::Ready;
                    }
                    DownloadEvent::Failed(why) => self.fail(why),
                    DownloadEvent::Cancelled => {}
                }
            }
            #[cfg(not(target_os = "windows"))]
            Message::Install(InstallEvent::Status(status)) => self.status = status,
            #[cfg(not(target_os = "windows"))]
            Message::Install(InstallEvent::Progress(fraction)) => self.fraction = fraction,
            #[cfg(not(target_os = "windows"))]
            Message::Install(InstallEvent::Finished(installed)) => self.installed(installed),
            // The authentication dialog was dismissed: the package is still
            // there, and the old build can have its windows straight back.
            #[cfg(not(target_os = "windows"))]
            Message::Install(InstallEvent::Cancelled) => {
                self.reopen_closed();
                self.note = Some(t("Installation was cancelled."));
                self.page = Page::Ready;
            }
            #[cfg(not(target_os = "windows"))]
            Message::Install(InstallEvent::Failed(why)) => {
                self.reopen_closed();
                self.fail(why);
            }
            #[cfg(not(target_os = "windows"))]
            Message::Closed { windows, survivors } => {
                if survivors.is_empty() {
                    self.reopen = windows
                        .into_iter()
                        .map(|window| window.reopen)
                        .filter(|reopen| !reopen.is_empty())
                        .collect();
                    self.install_download();
                    return;
                }
                // A window stayed open: an export is still encoding. Put back
                // those that did close and leave the install for later.
                let closed = windows
                    .into_iter()
                    .filter(|window| !survivors.contains(&window.pid))
                    .map(|window| window.reopen)
                    .filter(|reopen| !reopen.is_empty())
                    .collect();
                (self.services.reopen)(closed);
                self.retry_to_ready = true;
                self.fail(t(
                    "An export is still running. Let it finish, then try again.",
                ));
            }
            #[cfg(not(target_os = "windows"))]
            Message::Restarted => {
                self.reopen_closed();
                tx.close_window();
            }
            #[cfg(target_os = "windows")]
            Message::Closed(Ok(reopen)) => {
                self.reopen = reopen;
                self.install_download();
            }
            #[cfg(target_os = "windows")]
            Message::Closed(Err(platform::StillOpen)) => {
                self.retry_to_ready = true;
                self.fail(t(
                    "ApexShot could not close every window. Close them, then try again.",
                ));
            }
            // The installer and its watcher are running by now.
            #[cfg(target_os = "windows")]
            Message::Launched => {
                self.leave();
                tx.close_window();
            }
            Message::LinkFailed => self.link_failed = true,
            Message::Present => tx.focus_window("main"),
        }
    }

    /// Take the reports in, look again while blocked and keep the bar moving.
    /// True when the window changed.
    pub(super) fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.now = now;
        let mut changed = false;
        while let Ok(message) = self.receiver.try_recv() {
            self.answered(message, tx);
            changed = true;
        }
        match &self.page {
            Page::Recording { .. } | Page::Work(_) => {
                if now >= self.next_look {
                    self.next_look = now + LOOK_AGAIN;
                    let seen = if let Page::Recording { .. } = self.page {
                        Page::Recording {
                            running: (self.services.recording)(),
                        }
                    } else {
                        Page::Work((self.services.open_work)())
                    };
                    changed |= self.page != seen;
                    self.page = seen;
                }
                tx.wake_at(self.next_look);
            }
            Page::Installing if self.fraction.is_none() => {
                tx.wake_at(now + PULSE_FRAME);
                changed = true;
            }
            _ => {}
        }
        changed
    }
}

/// Windows downloads the release's installer and hands over to it, through the
/// same steps as the GTK window.
#[cfg(target_os = "windows")]
impl State {
    /// The release already names its installer.
    fn fetch_assets(&mut self) {
        self.assets = Some(self.update.assets());
    }

    fn begin(&mut self) {
        self.download();
    }

    /// "Install now": hold for an export, list the open windows, or install.
    fn request_install(&mut self) {
        match platform::gate(&self.services.install) {
            platform::Gate::Exporting => self.export_blocked(),
            platform::Gate::Clear => self.install_download(),
            platform::Gate::Open(open) => {
                self.page = Page::Work(platform::open_windows::summary(&open));
            }
        }
    }

    fn close_and_install(&mut self) {
        let open = match platform::gate(&self.services.install) {
            platform::Gate::Exporting => return self.export_blocked(),
            platform::Gate::Clear => return self.install_download(),
            platform::Gate::Open(open) => open,
        };
        self.status = t("Saving your work…");
        self.fraction = None;
        self.page = Page::Installing;
        let effects = self.services.install;
        self.run(move |report| {
            report(Message::Closed(platform::close_windows(&effects, &open)));
        });
    }

    fn install_download(&mut self) {
        let Some(downloaded) = self.downloaded.clone() else {
            return;
        };
        let reopen = std::mem::take(&mut self.reopen);
        match platform::start_installer(&self.services.install, &downloaded.package, reopen) {
            // The installer replaces this program, so the window goes. Until it
            // does, nothing is left to press twice.
            Ok(()) => {
                self.status = t("Installing...");
                self.page = Page::Installing;
                self.run(|report| report(Message::Launched));
            }
            Err(why) => self.fail(why),
        }
    }

    fn export_blocked(&mut self) {
        self.retry_to_ready = true;
        self.fail(t(
            "An export is still running. Let it finish, then try again.",
        ));
    }
}

/// A link under the facts.
fn notes_link(th: &Theme) -> El {
    row()
        .key("notes")
        .role("link")
        .label(t("Release notes"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .gap(4.0)
        .items_center()
        .child(styled(t("Release notes"), 12.0, 600.0, th.text_secondary))
        .child(glyph(Glyph::ArrowUpRight, 12.0, th.text_secondary))
        .on_press(|s: &mut State, _: &mut Tx| {
            let url = s.update.release_url.clone();
            let open = s.services.open;
            s.link_failed = false;
            s.run(move |report| {
                if !open(&url) {
                    report(Message::LinkFailed);
                }
            });
        })
}

fn available_extra(s: &State, th: &Theme) -> El {
    let mut rows = vec![
        (
            t("Installed version"),
            env!("CARGO_PKG_VERSION").to_string(),
        ),
        (t("Latest version"), s.update.version.clone()),
    ];
    if let Some(assets) = s.assets.as_ref().filter(|assets| assets.package.size > 0) {
        rows.push((
            t("Download size"),
            download::format_bytes(assets.package.size),
        ));
    }
    let mut block = col()
        .w_full()
        .pt(8.0)
        .gap(10.0)
        .child(card::facts(th, &rows));
    if !s.update.release_url.trim().is_empty() {
        block = block.child(notes_link(th));
    }
    block
}

fn downloading_extra(s: &State, th: &Theme) -> El {
    let transfer = &s.transfer;
    col()
        .w_full()
        .pt(8.0)
        .child(card::facts(th, &[(t("Filename"), transfer.name.clone())]))
        .child(card::progress(
            th,
            Feature::Update,
            transfer.done,
            transfer.status.clone(),
            download::progress_text(transfer.received, transfer.total),
        ))
        .child(
            row()
                .w_full()
                .pt(4.0)
                .justify_between()
                .child(styled(
                    download::size_text(transfer.received, transfer.total),
                    12.0,
                    400.0,
                    th.text_muted,
                ))
                .child(styled(
                    download::format_rate(transfer.rate),
                    12.0,
                    400.0,
                    th.text_muted,
                )),
        )
}

pub(super) fn content(s: &State, th: &Theme) -> card::Card {
    let version = [("version", s.update.version.as_str())];
    let update =
        |title: String, body: String| card::Card::new(Feature::Update, Icon::Update, title, body);
    let mut content = match &s.page {
        Page::Available => {
            let mut content = update(
                t("Update available"),
                tfmt("ApexShot v{version} is ready to install.", &version),
            );
            content.extra = Some(available_extra(s, th));
            if let Some(why) = platform::refusal(&s.method) {
                content.notes.push(why.to_string());
            }
            if s.link_failed {
                content.notes.push(t(
                    "Couldn't open your browser. Copy the link and open it yourself.",
                ));
                content.notes.push(s.update.release_url.clone());
            }
            let mut now = Action::new("primary", t("Update now"));
            now.enabled = platform::can_start(&s.method, s.assets.is_some());
            content.main = Some(now);
            content.others = vec![Action::new("later", t("Later"))];
            content
        }
        Page::Downloading => {
            let mut content = update(
                t("Downloading update"),
                tfmt(
                    "ApexShot v{version} is on its way. Keep this window open.",
                    &version,
                ),
            );
            content.extra = Some(downloading_extra(s, th));
            content.others = vec![Action::new("cancel", t("Cancel download"))];
            content
        }
        Page::Ready => {
            let mut content = update(
                t("Update ready"),
                tfmt("ApexShot v{version} has finished downloading.", &version),
            );
            let name = s
                .downloaded
                .as_ref()
                .map(|downloaded| downloaded.package_name.clone())
                .unwrap_or_default();
            content.extra = Some(col().w_full().pt(8.0).child(card::facts(
                th,
                &[
                    (t("Filename"), name),
                    (t("Status"), t("Downloaded")),
                    (t("File size"), download::format_bytes(s.transfer.received)),
                ],
            )));
            content.notes = s.note.clone().into_iter().collect();
            content.main = Some(Action::new("install", t("Install now")));
            content.others = vec![Action::new("later", t("Later"))];
            content
        }
        Page::Recording { running } => {
            let mut content = update(
                t("Finish your recording first"),
                t("Installing restarts ApexShot, which would stop the recording in progress."),
            );
            let mut install = Action::new("install", t("Install now"));
            install.enabled = !running;
            content.main = Some(install);
            content.others = vec![Action::new("later", t("Later"))];
            content
        }
        Page::Work(work) => {
            let mut content = update(
                t("Your work will reopen"),
                t("These windows close while ApexShot updates and reopen with your edits afterwards:"),
            );
            let rows: Vec<_> = work
                .iter()
                .map(|line| (line.clone(), String::new()))
                .collect();
            content.extra = Some(col().w_full().pt(8.0).child(card::facts(th, &rows)));
            content.main = Some(Action::new("close-and-install", t("Install now")));
            content.others = vec![Action::new("back", t("Back"))];
            content
        }
        Page::Installing => {
            let (title, body) = platform::installing_copy(&s.update.version);
            let mut content = update(title, body);
            content.extra = Some(match s.fraction {
                Some(done) => card::progress(
                    th,
                    Feature::Update,
                    done as f32,
                    s.status.clone(),
                    format!("{:.0}%", done.clamp(0.0, 1.0) * 100.0),
                ),
                None => card::pulse(th, Feature::Update, s.now, s.status.clone()),
            });
            content
        }
        Page::Done => {
            let mut content = card::Card::new(
                Feature::Success,
                Icon::Connected,
                t("ApexShot is up to date"),
                tfmt("ApexShot v{version} is installed.", &version),
            );
            content.notes = s.note.clone().into_iter().collect();
            if s.restartable {
                let mut restart = Action::new("restart", t("Restart ApexShot"));
                restart.enabled = !s.restarting;
                content.main = Some(restart);
                content.others = vec![Action::new("later", t("Close"))];
            } else {
                content.main = Some(Action::new("later", t("Close")));
            }
            content
        }
        Page::Failed => {
            let mut content = card::Card::new(
                Feature::Failure,
                Icon::Failed,
                t("Update failed"),
                tfmt("ApexShot v{version} could not be updated.", &version),
            );
            content.notes = vec![s.failure.clone()];
            content.main = Some(Action::new("retry", t("Try again")));
            content.others = vec![Action::new("later", t("Close"))];
            content
        }
    };
    content.minimizable = true;
    content
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    card::view(&th, content(s, &th), |id, button| {
        button.on_press(move |s: &mut State, tx: &mut Tx| press(s, id, tx))
    })
}

fn press(s: &mut State, id: &str, tx: &mut Tx) {
    match id {
        "primary" => {
            s.begin();
            // The terminal updater takes over from here.
            if platform::hands_over(&s.method) && s.page != Page::Failed {
                s.leave();
                tx.close_window();
            }
        }
        "install" => s.request_install(),
        "close-and-install" => s.close_and_install(),
        "back" => s.page = Page::Ready,
        "retry" => {
            if std::mem::take(&mut s.retry_to_ready) {
                s.page = Page::Ready;
            } else {
                s.begin();
            }
        }
        #[cfg(not(target_os = "windows"))]
        "restart" => {
            s.restarting = true;
            let (restart, method) = (s.services.restart, s.method.clone());
            s.run(move |report| {
                restart(&method);
                report(Message::Restarted);
            });
        }
        "minimize" => tx.minimize(),
        // Later, Cancel download and the close button.
        _ => {
            // Closing the done page must leave the user where they were.
            s.leave();
            tx.close_window();
        }
    }
}

/// Escape leaves, except in the middle of a download or an install.
pub(super) fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape && !matches!(s.page, Page::Downloading | Page::Installing) {
        s.leave();
        tx.close_window();
        return true;
    }
    false
}

pub(super) fn ready(s: &mut State, waker: Waker) {
    s.waker = Some(waker);
    if let Some(present) = s.present.take() {
        // Waits for as long as the window lives, so it is not one of the jobs.
        let (sender, waker) = (s.sender.clone(), s.waker.clone());
        std::thread::spawn(move || {
            while present.recv_blocking().is_ok() {
                if sender.send(Message::Present).is_err() {
                    break;
                }
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }
    s.fetch_assets();
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.tick(now, tx)
}

/// Show the window for `update`; `present` hears a second launch.
#[cfg(not(target_os = "windows"))]
pub(crate) fn run(update: UpdateInfo, present: async_channel::Receiver<()>) {
    let method = install::detect();
    let restartable = match method {
        // The sandbox needs the host's Flatpak instance to start the new build.
        InstallMethod::Flatpak => crate::update_window::flatpak_spawn_available(),
        _ => true,
    };
    let mut state = State::new(
        update,
        method,
        restartable,
        Services::system(),
        Appearance::load(),
    );
    state.present = Some(present);
    open(state);
}

/// Show the window for the release the Windows check found.
#[cfg(target_os = "windows")]
pub(crate) fn run(release: platform::Release) {
    open(State::new(
        release.into(),
        InstallMethod,
        false,
        Services::system(),
        Appearance::load(),
    ));
}

fn open(state: State) {
    let mut spec = window::spec(window::Card {
        title: t("ApexShot Update"),
        width: WIDTH,
        view,
        poll: Some(poll),
        setup: Some(ready),
    });
    spec.on_key = Some(on_key);
    // Rune ends the process as the window closes, so whatever an update owes
    // (the installer, its watcher, reopened windows) is started before that.
    App::new(spec)
        .with_state(state)
        .fit_content_height()
        .centered()
        .app_id(crate::app_identity::app_id())
        .titlebar(Titlebar::new(44.0).own_frame(true).controls(false))
        .on_close_request(|s: &mut State, _: &mut Tx| {
            s.leave();
            CloseResponse::Close
        })
        .run();
}
