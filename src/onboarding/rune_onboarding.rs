//! Experimental Rune port of first-run onboarding.
//!
//! Built with the `rune-onboarding` feature and selected with
//! `APEXSHOT_ONBOARDING_BACKEND=rune`; the GTK window stays the default while
//! this one is brought to parity. The steps, copy, drawing code and setup
//! actions are the GTK window's.

mod art;
mod cloud;
mod pages;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod widgets;

use std::sync::mpsc;
use std::time::Duration;

use rune::{App, AppSpec, Titlebar, Tx, Waker};

use self::cloud::CloudView;
use super::OnboardingStep;
use crate::app_links::{classify_link, AppLink};
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::config::AppConfig;
use crate::i18n::{t, tfmt};

const BACKEND_ENV: &str = "APEXSHOT_ONBOARDING_BACKEND";

const WIDTH: f32 = super::BASE_WIDTH as f32;
const HEIGHT: f32 = super::BASE_HEIGHT as f32;
/// Room for the widest page and its insets.
const PANE_WIDTH: f32 = WIDE_PAGE + 2.0 * super::PAGE_INSET as f32;
/// The column of a page, and of the Capturing step, whose longer lines the GTK
/// window stretches to fit.
const PAGE: f32 = 384.0;
const WIDE_PAGE: f32 = 468.0;
/// Short of this the tallest page would be cut off.
const MIN_HEIGHT: f32 = 720.0;
const SECTION_GAP: f32 = super::SECTION_GAP as f32;
/// How long after a page appears its last block is in place.
const ENTRANCE_MS: f64 = 1000.0;
const WELCOME_ENTRANCE_MS: f64 = 1950.0;
/// How long a copy button says what happened.
const COPIED_SECONDS: f64 = 1.6;

/// Whether this process was asked to draw onboarding with Rune.
pub(super) fn selected() -> bool {
    std::env::var(BACKEND_ENV).is_ok_and(|backend| backend.eq_ignore_ascii_case("rune"))
}

/// Everything the window does outside itself, so tests can stand in for it.
#[derive(Clone, Copy)]
struct Services {
    config: fn() -> AppConfig,
    spawn: fn(Box<dyn FnOnce() + Send>),
    begin_login: fn() -> Result<DeviceLogin, LoginError>,
    poll_login: fn(&str) -> Result<Option<CloudAccount>, LoginError>,
    on_connected: fn(),
    open_url: fn(&str) -> Result<(), String>,
    test_screenshot: fn(),
    finish: fn() -> std::io::Result<()>,
}

impl Services {
    fn system() -> Self {
        Self {
            config: || crate::config::load_config().sanitized(),
            spawn: |job| {
                std::thread::spawn(job);
            },
            begin_login: crate::cloud::auth::begin_device_login,
            poll_login: crate::cloud::auth::poll_device_login,
            on_connected: super::cloud::select_hosted_destination,
            open_url: crate::utils::open::open_url,
            test_screenshot: super::howto::take_test_screenshot,
            finish: super::complete_setup,
        }
    }
}

/// What worker threads report back. The `session` and `page` they started from
/// tell a late answer apart from a current one.
enum Message {
    LoginStarted {
        session: u64,
        result: Result<DeviceLogin, LoginError>,
    },
    Polled {
        session: u64,
        result: Result<Option<CloudAccount>, LoginError>,
    },
    BrowserFailed {
        page: u64,
        error: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyButton {
    Code,
    Link,
    Extension,
}

struct Copied {
    button: CopyButton,
    ok: bool,
    until: f64,
}

struct State {
    services: Services,
    step: OnboardingStep,
    /// Counts navigations, so each one mounts a new page.
    page: u64,
    /// Counts sign-ins and navigations; either ends the sign-in before it.
    session: u64,
    /// When the page appeared on the window clock; `None` before first frame.
    shown_at: Option<f64>,
    clock: f64,
    /// The entrance has been drawn to its end.
    settled: bool,
    cloud: CloudView,
    /// Area, full screen and recording bindings.
    shortcuts: [String; 3],
    copied: Option<Copied>,
    browser_error: Option<String>,
    save_failed: bool,
    forced_dark: Option<bool>,
    rtl: bool,
    sender: mpsc::Sender<Message>,
    inbox: mpsc::Receiver<Message>,
    waker: Option<Waker>,
}

fn shortcuts(config: &AppConfig) -> [String; 3] {
    use super::howto::display_shortcut;
    [
        display_shortcut(&config.shortcut_capture_area, "Shift+Super+4"),
        display_shortcut(&config.shortcut_capture_fullscreen, "Shift+Super+3"),
        display_shortcut(&config.shortcut_open_recording_ui, "Ctrl+Alt+R"),
    ]
}

impl State {
    /// A window at Welcome, or, for the website's Cloud connect link, at the
    /// Cloud step with sign-in under way when no account is linked.
    fn new(services: Services, cloud_connect: bool) -> Self {
        let config = (services.config)();
        let (sender, inbox) = mpsc::channel();
        let mut cloud = CloudView::for_config(&config);
        if cloud_connect && matches!(cloud, CloudView::Intro) {
            cloud = CloudView::Connecting(Default::default());
        }
        Self {
            services,
            step: if cloud_connect {
                OnboardingStep::Cloud
            } else {
                OnboardingStep::Welcome
            },
            page: 0,
            session: 0,
            shown_at: None,
            clock: 0.0,
            settled: false,
            cloud,
            shortcuts: shortcuts(&config),
            copied: None,
            browser_error: None,
            save_failed: false,
            forced_dark: config.forced_dark_theme(),
            rtl: crate::i18n::is_rtl(&config.ui_language),
            sender,
            inbox,
            waker: None,
        }
    }

    fn content_width(&self) -> f32 {
        if self.step == OnboardingStep::HowToUse {
            WIDE_PAGE
        } else {
            PAGE
        }
    }

    /// Milliseconds since the page appeared.
    fn elapsed_ms(&self) -> f64 {
        self.shown_at
            .map_or(0.0, |shown| (self.clock - shown) * 1000.0)
    }

    fn go(&mut self, step: OnboardingStep, tx: &mut Tx) {
        let config = (self.services.config)();
        self.step = step;
        self.page += 1;
        self.session += 1;
        self.clock = tx.clock();
        self.shown_at = Some(self.clock);
        self.settled = false;
        self.copied = None;
        self.browser_error = None;
        self.save_failed = false;
        self.cloud = CloudView::for_config(&config);
        self.shortcuts = shortcuts(&config);
    }

    /// The website's Cloud connect link reached a window that is already open.
    fn connect_from_link(&mut self, tx: &mut Tx) {
        // A device-code view on screen is already what the link asks for.
        if self.step == OnboardingStep::Cloud && matches!(self.cloud, CloudView::Connecting(_)) {
            return;
        }
        self.go(OnboardingStep::Cloud, tx);
        if matches!(self.cloud, CloudView::Intro) {
            self.start_connect();
        }
    }

    /// Run `job` off the UI thread and wake the window with its answer.
    fn background(&self, job: impl FnOnce() -> Option<Message> + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        (self.services.spawn)(Box::new(move || {
            let Some(message) = job() else {
                return;
            };
            if sender.send(message).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    fn open_in_browser(&mut self, url: String) {
        self.browser_error = None;
        let open = self.services.open_url;
        let page = self.page;
        self.background(move || {
            open(&url)
                .err()
                .map(|error| Message::BrowserFailed { page, error })
        });
    }

    fn copy(&mut self, button: CopyButton, value: String, tx: &mut Tx) {
        tx.copy_then(value, move |s: &mut State, result, tx| {
            if let Err(error) = &result {
                eprintln!("[onboarding] failed to copy: {error}");
            }
            s.report_copy(button, result.is_ok(), tx);
        });
    }

    /// Say on `button` how its copy went, then restore its label.
    fn report_copy(&mut self, button: CopyButton, ok: bool, tx: &mut Tx) {
        let until = tx.clock() + COPIED_SECONDS;
        self.copied = Some(Copied { button, ok, until });
        tx.wake_at(until);
    }

    fn copy_label(&self, button: CopyButton, idle: String) -> String {
        match &self.copied {
            Some(copied) if copied.button == button && copied.ok => t("Copied"),
            Some(copied) if copied.button == button => t("Copy failed"),
            _ => idle,
        }
    }

    fn finish(&mut self, tx: &mut Tx) {
        match (self.services.finish)() {
            Ok(()) => tx.close_window(),
            Err(error) => {
                eprintln!("[onboarding] Failed to save setup state: {error}");
                self.save_failed = true;
            }
        }
    }

    fn receive(&mut self, message: Message, tx: &mut Tx) -> bool {
        match message {
            Message::LoginStarted { session, result } if session == self.session => {
                self.login_started(result);
            }
            Message::Polled { session, result } if session == self.session => {
                self.polled(result, tx);
            }
            Message::BrowserFailed { page, error } if page == self.page => {
                self.browser_error = Some(tfmt(
                    "Couldn't open a browser: {error}. Use Copy link and open it yourself.",
                    &[("error", &error)],
                ));
            }
            _ => return false,
        }
        true
    }

    /// One turn of the window's own work: answers from workers, sign-in timers,
    /// and the frames of a page's entrance.
    fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.clock = now;
        let mut changed = false;
        if self.shown_at.is_none() {
            self.shown_at = Some(now);
            changed = true;
        }
        while let Ok(message) = self.inbox.try_recv() {
            changed |= self.receive(message, tx);
        }
        changed |= self.run_login_timers(now, tx);
        if let Some(copied) = &self.copied {
            if now >= copied.until {
                self.copied = None;
                changed = true;
            }
        }
        if !self.settled {
            changed = true;
            let entrance = if self.step == OnboardingStep::Welcome {
                WELCOME_ENTRANCE_MS
            } else {
                ENTRANCE_MS
            };
            if self.elapsed_ms() >= entrance {
                self.settled = true;
            } else {
                tx.wake_after(Duration::ZERO);
            }
        }
        changed
    }
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.tick(now, tx)
}

/// A later launch's link, or this one's.
fn open_link(s: &mut State, url: &str, tx: &mut Tx) {
    if classify_link(url) == AppLink::CloudConnect {
        s.connect_from_link(tx);
    }
    tx.focus_window("main");
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((PANE_WIDTH, MIN_HEIGHT)),
        poll: Some(poll),
        setup: Some(|s: &mut State, waker| {
            s.waker = Some(waker);
            s.request_login();
        }),
        ..AppSpec::without_init(t("ApexShot Setup"), (WIDTH, HEIGHT), view::view)
    }
}

/// Open onboarding and return when its window closes. A launch while one is
/// already open hands over to it and returns at once.
pub(super) fn run(cloud_connect: bool) {
    let instance = format!("{}.rune_onboarding", crate::app_identity::app_id());
    if !rune::single_instance(&instance) {
        return;
    }
    App::new(spec())
        .with_state(State::new(Services::system(), cloud_connect))
        .app_id(crate::app_identity::app_id())
        .titlebar(Titlebar::new(40.0).own_frame(true).controls(false))
        .on_open_url(open_link)
        .on_ready(|_| {
            crate::launch_telemetry::report_rune_window_shown(
                crate::launch_telemetry::LaunchWindow::Onboarding,
            );
        })
        .run();
}
