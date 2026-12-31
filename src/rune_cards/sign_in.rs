//! Cloud sign-in as a window of its own: what the account is for, the one-time
//! code, then who it connected. It runs as its own process, and the window
//! that asked for it reads what it prints and how it exits.

use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use rune::{col, Cursor, Cx, El, Tx, Waker};

use super::card::{self, Action, Feature, WIDTH};
use super::icon::Icon;
use super::window::{self, Appearance};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::cloud::sign_in::{format_countdown, login_error_message, Intro};
use crate::i18n::{t, tfmt};
use crate::rune_ui::styled;

/// Printed as soon as the account is in, so the caller can carry on without
/// waiting for the card to close.
pub(crate) const CONNECTED_LINE: &str = "apexshot-sign-in: connected";
/// How the card's process exits.
pub(crate) const EXIT_CONNECTED: i32 = 0;
pub(crate) const EXIT_DISMISSED: i32 = 1;
/// A card asking for a code was already open, and was brought forward.
pub(crate) const EXIT_HANDED_OVER: i32 = 2;

/// How long the card stays after the account connects.
const CLOSE_AFTER: f64 = 1.5;
const COPIED_FOR: f64 = 1.5;

/// Who asked for the card, which decides where it starts and what it says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Purpose {
    /// An upload from a signed-out device.
    Upload,
    /// A copied capture that could have been a link.
    Nudge,
    /// Connect from Settings or History.
    Connect,
}

impl Purpose {
    pub(crate) fn arg(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Nudge => "nudge",
            Self::Connect => "connect",
        }
    }

    pub(crate) fn from_arg(value: &str) -> Option<Self> {
        [Self::Upload, Self::Nudge, Self::Connect]
            .into_iter()
            .find(|purpose| purpose.arg() == value)
    }

    fn intro(self) -> Intro {
        match self {
            Self::Nudge => Intro::cloud_nudge(),
            Self::Upload | Self::Connect => Intro::sign_in(),
        }
    }

    fn success(self) -> String {
        match self {
            Self::Upload | Self::Nudge => t("Uploading your capture…"),
            Self::Connect => t("Your next capture gets a share link."),
        }
    }
}

/// What the card asks of the rest of the app.
#[derive(Clone, Copy)]
pub(super) struct Services {
    pub begin: fn() -> Result<DeviceLogin, LoginError>,
    pub poll: fn(&str) -> Result<Option<CloudAccount>, LoginError>,
    /// Open the sign-in page; false when no browser could be started.
    pub open: fn(&str) -> bool,
    pub copy: fn(&str) -> bool,
    /// The invitation's button was pressed.
    pub invited: fn(),
    /// The account is in.
    pub announce: fn(),
    pub spawn: fn(Box<dyn FnOnce() + Send>),
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            begin: crate::cloud::auth::begin_device_login,
            poll: crate::cloud::auth::poll_device_login,
            open: |url| crate::utils::open::open_url(url).is_ok(),
            copy: |text| crate::utils::clipboard::copy_text_to_clipboard(text).is_ok(),
            invited: crate::usage_telemetry::record_cloud_nudge_clicked,
            announce: || {
                // The capture shell gates auto-upload on its mirror.
                #[cfg(target_os = "windows")]
                if let Err(error) = crate::settings::actions::sync_shell_settings_on_start() {
                    eprintln!("[cloud] could not refresh the shell settings: {error}");
                }
                let mut out = std::io::stdout();
                let _ = writeln!(out, "{CONNECTED_LINE}").and_then(|()| out.flush());
            },
            spawn: |job| {
                std::thread::spawn(job);
            },
        }
    }
}

/// One device code, from asking for it to its answer.
#[derive(Default)]
pub(super) struct Code {
    pub(super) login: Option<DeviceLogin>,
    pub(super) browser_failed: bool,
    polling: bool,
    next_poll: f64,
    expires_at: f64,
    /// Whole seconds left on the code, as shown.
    pub(super) seconds_left: u64,
}

pub(super) enum Step {
    Intro,
    Code(Code),
    Failed(String),
    Connected { email: String, close_at: f64 },
}

enum Message {
    Started(Result<DeviceLogin, LoginError>),
    Polled(Result<Option<CloudAccount>, LoginError>),
    Browser(bool),
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) purpose: Purpose,
    pub(super) services: Services,
    pub(super) step: Step,
    /// Answers for an earlier code are ignored.
    session: u64,
    sender: Sender<(u64, Message)>,
    receiver: Receiver<(u64, Message)>,
    waker: Option<Waker>,
    pub(super) copied_until: Option<f64>,
    /// Read after the window closes, to pick the exit code.
    pub(super) connected: Rc<Cell<bool>>,
}

impl State {
    pub(super) fn new(purpose: Purpose, services: Services, appearance: Appearance) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            appearance,
            purpose,
            services,
            step: match purpose {
                Purpose::Connect => Step::Code(Code::default()),
                Purpose::Upload | Purpose::Nudge => Step::Intro,
            },
            session: 0,
            sender,
            receiver,
            waker: None,
            copied_until: None,
            connected: Rc::default(),
        }
    }

    /// Run `job` off the window thread and hand its answer to `poll`.
    fn ask(&self, job: impl FnOnce() -> Message + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        let session = self.session;
        (self.services.spawn)(Box::new(move || {
            if sender.send((session, job())).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    /// Show the code step and ask for a fresh code.
    fn start(&mut self) {
        self.session += 1;
        self.step = Step::Code(Code::default());
        self.copied_until = None;
        let begin = self.services.begin;
        self.ask(move || Message::Started(begin()));
    }

    fn open_page(&mut self) {
        let Step::Code(code) = &mut self.step else {
            return;
        };
        let Some(login) = &code.login else {
            return;
        };
        let url = login.browser_uri().to_string();
        code.browser_failed = false;
        let open = self.services.open;
        self.ask(move || Message::Browser(open(&url)));
    }

    fn copy_code(&mut self, tx: &mut Tx) {
        let Step::Code(Code {
            login: Some(login), ..
        }) = &self.step
        else {
            return;
        };
        if (self.services.copy)(&login.user_code) {
            let until = tx.clock() + COPIED_FOR;
            self.copied_until = Some(until);
            tx.wake_at(until);
        }
    }

    fn fail(&mut self, error: &LoginError) {
        eprintln!("[cloud] Sign-in failed: {error}");
        self.step = Step::Failed(login_error_message(error));
    }

    fn answered(&mut self, message: Message, now: f64, tx: &mut Tx) {
        match message {
            Message::Started(Ok(login)) => {
                let Step::Code(code) = &mut self.step else {
                    return;
                };
                code.next_poll = now + login.interval_secs.max(1) as f64;
                code.expires_at = now + login.expires_in_secs.max(1) as f64;
                code.seconds_left = login.expires_in_secs.max(1);
                code.login = Some(login);
                self.open_page();
            }
            Message::Polled(Ok(Some(account))) => {
                let close_at = now + CLOSE_AFTER;
                self.step = Step::Connected {
                    email: account.email.trim().to_string(),
                    close_at,
                };
                self.connected.set(true);
                (self.services.announce)();
                tx.wake_at(close_at);
            }
            Message::Polled(Ok(None)) => {
                if let Step::Code(code) = &mut self.step {
                    code.polling = false;
                }
            }
            Message::Started(Err(error)) | Message::Polled(Err(error)) => self.fail(&error),
            Message::Browser(opened) => {
                if let Step::Code(code) = &mut self.step {
                    code.browser_failed = !opened;
                }
            }
        }
    }

    /// Take the answers in, poll on the server's interval, count the code down
    /// and close once connected. True when the card changed.
    pub(super) fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok((session, message)) = self.receiver.try_recv() {
            if session == self.session {
                self.answered(message, now, tx);
                changed = true;
            }
        }
        if let Some(until) = self.copied_until {
            if now >= until {
                self.copied_until = None;
                changed = true;
            } else {
                tx.wake_at(until);
            }
        }
        match &mut self.step {
            Step::Connected { close_at, .. } => {
                if now >= *close_at {
                    tx.close_window();
                } else {
                    tx.wake_at(*close_at);
                }
            }
            Step::Code(code) => {
                let Some(login) = &code.login else {
                    return changed;
                };
                if now >= code.expires_at {
                    self.fail(&LoginError::Expired);
                    return true;
                }
                let left = (code.expires_at - now).ceil() as u64;
                changed |= std::mem::replace(&mut code.seconds_left, left) != left;
                let mut due = None;
                if now >= code.next_poll {
                    code.next_poll = now + login.interval_secs.max(1) as f64;
                    if !code.polling {
                        code.polling = true;
                        due = Some(login.device_code.clone());
                    }
                }
                // The next whole second of the countdown, or the next poll.
                let next_second = code.expires_at - (left as f64 - 1.0);
                tx.wake_at(code.next_poll.min(next_second));
                if let Some(device_code) = due {
                    let poll = self.services.poll;
                    self.ask(move || Message::Polled(poll(&device_code)));
                }
            }
            Step::Intro | Step::Failed(_) => {}
        }
        changed
    }
}

/// The code and how long it has left.
fn code_block(code: &Code, th: &Theme) -> El {
    let cells = card::code_cells(
        th,
        code.login
            .as_ref()
            .map_or("    -    ", |login| &login.user_code),
    );
    let (status, color) = match code.login {
        None => (t("Starting…"), th.text_muted),
        Some(_) => {
            let waiting = t("Waiting for you to authorize…");
            let left = tfmt(
                "Expires in {time}",
                &[("time", &format_countdown(code.seconds_left))],
            );
            // The last minute is worth noticing.
            let color = if code.seconds_left <= 60 {
                th.danger
            } else {
                th.text_muted
            };
            (format!("{waiting} · {left}"), color)
        }
    };
    let cells = if code.login.is_some() {
        cells
            .role("button")
            .label(t("Copy code"))
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State, tx: &mut Tx| s.copy_code(tx))
    } else {
        cells
    };
    col().w_full().gap(8.0).child(cells).child(
        styled(status, 12.0, 400.0, color)
            .wrap()
            .w_full()
            .key("status"),
    )
}

pub(super) fn content(s: &State, th: &Theme) -> card::Card {
    match &s.step {
        Step::Intro => {
            let intro = s.purpose.intro();
            let mut content =
                card::Card::new(Feature::Cloud, Icon::SignIn, intro.headline, intro.lede);
            content.main = Some(Action::new("primary", intro.primary));
            content.others = vec![Action::new("not-now", t("Not now"))];
            content
        }
        Step::Code(code) => {
            let mut content = card::Card::new(
                Feature::Cloud,
                Icon::Device,
                t("Authorize this device"),
                t("Enter this code in your browser to link this device."),
            );
            content.extra = Some(code_block(code, th));
            if code.browser_failed {
                content.notes.push(t(
                    "Couldn't open your browser. Copy the link and open it yourself.",
                ));
                if let Some(login) = &code.login {
                    content.notes.push(login.verification_uri.clone());
                }
            }
            let ready = code.login.is_some();
            let mut open = Action::new("primary", t("Open browser"));
            open.enabled = ready;
            content.main = Some(open);
            let mut copy = Action::new(
                "copy",
                if s.copied_until.is_some() {
                    t("Copied")
                } else {
                    t("Copy code")
                },
            );
            copy.enabled = ready;
            content.others = vec![copy];
            content
        }
        Step::Failed(why) => {
            let mut content = card::Card::new(
                Feature::Failure,
                Icon::Failed,
                t("Not connected"),
                why.clone(),
            );
            content.main = Some(Action::new("primary", t("Try again")));
            content
        }
        Step::Connected { email, .. } => {
            let title = if email.is_empty() {
                t("Connected")
            } else {
                tfmt("Connected as {email}", &[("email", email)])
            };
            card::Card::new(
                Feature::Success,
                Icon::Connected,
                title,
                s.purpose.success(),
            )
        }
    }
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    card::view(&th, content(s, &th), |id, button| {
        button.on_press(move |s: &mut State, tx: &mut Tx| press(s, id, tx))
    })
}

fn press(s: &mut State, id: &str, tx: &mut Tx) {
    match id {
        "primary" => match s.step {
            Step::Intro => {
                if s.purpose == Purpose::Nudge {
                    (s.services.invited)();
                }
                s.start();
            }
            Step::Code(_) => s.open_page(),
            Step::Failed(_) => s.start(),
            Step::Connected { .. } => {}
        },
        "copy" => s.copy_code(tx),
        _ => tx.close_window(),
    }
}

pub(super) fn ready(s: &mut State, waker: Waker) {
    s.waker = Some(waker);
    if s.purpose == Purpose::Connect {
        s.start();
    }
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.tick(now, tx)
}

/// Show the card and return the process's exit code.
pub(crate) fn run(purpose: Purpose) -> i32 {
    // One card asking for a code is enough; a second Connect brings it forward.
    if purpose == Purpose::Connect {
        let instance = format!("{}.rune_sign_in", crate::app_identity::app_id());
        if !rune::single_instance(&instance) {
            return EXIT_HANDED_OVER;
        }
    }
    let state = State::new(purpose, Services::system(), Appearance::load());
    let connected = Rc::clone(&state.connected);
    window::run(
        window::Card {
            title: crate::app_identity::app_name().to_string(),
            width: WIDTH,
            view,
            poll: Some(poll),
            setup: Some(ready),
        },
        state,
    );
    if connected.get() {
        EXIT_CONNECTED
    } else {
        EXIT_DISMISSED
    }
}
