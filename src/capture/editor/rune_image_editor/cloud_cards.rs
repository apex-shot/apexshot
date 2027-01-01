//! The ApexShot Cloud cards: connect this device before an upload, and the
//! card that says a free limit is reached or close.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

use rune::{Cursor, El, Tx, Waker};

use super::modal::{Modal, ModalHost};
use super::theme::Theme;
use crate::cloud::sign_in::Intro;
use crate::cloud::upload::CloudLimit;
use crate::i18n::t as tr;
use crate::rune_ui::card::{self, Card};
use crate::rune_ui::cloud;

/// How long "Connected as …" stays before the card leaves.
const CONNECTED_HOLD: Duration = Duration::from_millis(1500);

enum LoginMsg {
    Started {
        code: String,
        uri: String,
        expires_in: u64,
    },
    BrowserFailed,
    Connected(String),
    Failed(String),
}

pub(crate) struct SignIn<S> {
    step: Step,
    retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    inbox: Option<mpsc::Receiver<LoginMsg>>,
    cancel: Arc<AtomicBool>,
}

enum Step {
    Intro,
    Device(Device),
    Connected { email: String, since: Instant },
}

#[derive(Default)]
struct Device {
    code: String,
    uri: String,
    deadline: Option<Instant>,
    shown_seconds: u64,
    browser_failed: bool,
    error: Option<String>,
    copied: bool,
}

impl<S> Drop for SignIn<S> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub(crate) struct LimitCard {
    pub limit: CloudLimit,
    pub almost: bool,
}

/// The card asking to connect this device, running `retry` once it has.
pub(crate) fn sign_in<S>(retry: impl Fn(&mut S, &mut Tx) + 'static) -> Modal<S> {
    crate::usage_telemetry::record_upload_click_signed_out();
    Modal::SignIn(SignIn {
        step: Step::Intro,
        retry: Some(Box::new(retry)),
        inbox: None,
        cancel: Default::default(),
    })
}

/// A full or nearly full free limit.
pub(crate) fn limit<S>(limit: CloudLimit, almost: bool) -> Modal<S> {
    crate::usage_telemetry::record_upgrade_card_shown();
    Modal::Limit(LimitCard { limit, almost })
}

fn login(wake: Waker, cancel: Arc<AtomicBool>) -> mpsc::Receiver<LoginMsg> {
    use crate::cloud::auth::{begin_device_login, poll_device_login, LoginError};
    use crate::cloud::sign_in::login_error_message;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let tell = |message| {
            let sent = send.send(message).is_ok();
            wake();
            sent
        };
        let failed = |error: &LoginError| {
            eprintln!("[cloud] sign-in failed: {error}");
            LoginMsg::Failed(login_error_message(error))
        };
        let login = match begin_device_login() {
            Ok(login) => login,
            Err(error) => {
                tell(failed(&error));
                return;
            }
        };
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let uri = login.browser_uri().to_string();
        tell(LoginMsg::Started {
            code: login.user_code.clone(),
            uri: uri.clone(),
            expires_in: login.expires_in_secs,
        });
        if crate::utils::open::open_url(&uri).is_err() {
            tell(LoginMsg::BrowserFailed);
        }
        let deadline = Instant::now() + Duration::from_secs(login.expires_in_secs.max(1));
        loop {
            let next = Instant::now() + Duration::from_secs(login.interval_secs.max(1));
            while Instant::now() < next {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if Instant::now() >= deadline {
                tell(failed(&LoginError::Expired));
                return;
            }
            match poll_device_login(&login.device_code) {
                Ok(None) => {}
                Ok(Some(account)) => {
                    #[cfg(target_os = "windows")]
                    if let Err(error) = crate::settings::actions::sync_shell_settings_on_start() {
                        eprintln!("[cloud] could not refresh the shell settings: {error}");
                    }
                    tell(LoginMsg::Connected(account.email.trim().to_string()));
                    return;
                }
                Err(error) => {
                    tell(failed(&error));
                    return;
                }
            }
        }
    });
    receive
}

fn current<S: ModalHost>(s: &mut S) -> Option<&mut SignIn<S>> {
    match s.modals_mut().current_mut() {
        Some(Modal::SignIn(sign_in)) => Some(sign_in),
        _ => None,
    }
}

/// (Re)start the device flow with a fresh code.
fn start<S: ModalHost>(s: &mut S) {
    let Some(wake) = s.modal_waker() else {
        return;
    };
    let Some(card) = current(s) else { return };
    card.cancel.store(true, Ordering::Release);
    card.cancel = Default::default();
    card.inbox = Some(login(wake, card.cancel.clone()));
    card.step = Step::Device(Device::default());
}

/// Advance the sign-in card. Returns whether it needs a repaint.
pub(crate) fn poll<S: ModalHost>(s: &mut S, tx: &mut Tx) -> bool {
    let Some(card) = current(s) else { return false };
    let mut changed = false;
    let messages: Vec<_> = card.inbox.iter().flat_map(|rx| rx.try_iter()).collect();
    let mut connected = None;
    for message in messages {
        changed = true;
        let Step::Device(device) = &mut card.step else {
            continue;
        };
        match message {
            LoginMsg::Started {
                code,
                uri,
                expires_in,
            } => {
                device.code = code;
                device.uri = uri;
                device.shown_seconds = expires_in;
                device.deadline = Some(Instant::now() + Duration::from_secs(expires_in));
            }
            LoginMsg::BrowserFailed => device.browser_failed = true,
            LoginMsg::Failed(error) => {
                device.error = Some(error);
                device.deadline = None;
            }
            LoginMsg::Connected(email) => connected = Some(email),
        }
    }
    if let Some(email) = connected {
        card.step = Step::Connected {
            email,
            since: Instant::now(),
        };
        // Retry right away so closing the card early never drops the click;
        // anything it raises waits behind this card.
        if let Some(retry) = card.retry.take() {
            retry(s, tx);
        }
        tx.wake_after(CONNECTED_HOLD);
        return true;
    }
    match &mut card.step {
        Step::Device(device) => {
            if let Some(deadline) = device.deadline {
                let left = deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .ceil() as u64;
                changed |= left != device.shown_seconds;
                device.shown_seconds = left;
                if left > 0 {
                    tx.wake_after(Duration::from_millis(250));
                }
            }
        }
        Step::Connected { since, .. } => {
            let held = since.elapsed();
            if held >= CONNECTED_HOLD {
                s.modals_mut().close();
                return true;
            }
            tx.wake_after(CONNECTED_HOLD - held);
        }
        Step::Intro => {}
    }
    changed
}

/// `card` over the editor, with each button doing what `press` says for it.
fn modal_card<S: ModalHost>(t: &Theme, key: &'static str, card: Card) -> El {
    card::over(t, key, card, |id, button| {
        button.on_press(move |s: &mut S, tx: &mut Tx| press(s, id, tx))
    })
    .modal(false, |s: &mut S| s.modals_mut().close())
}

fn press<S: ModalHost>(s: &mut S, id: &str, _: &mut Tx) {
    match id {
        "signin-connect" => start(s),
        // "Open browser" on a code, "Try again" on a failure.
        "signin-open" => {
            let Some(Step::Device(device)) = current(s).map(|card| &mut card.step) else {
                return;
            };
            if device.error.is_some() {
                start(s);
            } else {
                device.browser_failed = crate::utils::open::open_url(&device.uri).is_err();
            }
        }
        "signin-copy" => copy_code(s),
        "limit-go-pro" => {
            crate::usage_telemetry::record_upgrade_clicked();
            open_link(crate::cloud::upgrade::BILLING_URL, "Could not open billing");
            s.modals_mut().close();
        }
        "limit-manage" => {
            open_link(
                crate::cloud::upgrade::DASHBOARD_URL,
                "Could not open the dashboard",
            );
            s.modals_mut().close();
        }
        // Not now, keep working and close.
        _ => s.modals_mut().close(),
    }
}

fn copy_code<S: ModalHost>(s: &mut S) {
    if let Some(Step::Device(device)) = current(s).map(|card| &mut card.step) {
        device.copied = crate::utils::clipboard::copy_text_to_clipboard(&device.code).is_ok();
    }
}

pub(crate) fn sign_in_card<S: ModalHost>(card_state: &SignIn<S>, t: &Theme) -> El {
    let card = match &card_state.step {
        Step::Intro => cloud::sign_in_intro(Intro::sign_in()),
        Step::Device(device) => match &device.error {
            Some(why) => cloud::sign_in_failed(why.clone()),
            None => {
                let step = cloud::Code {
                    code: (!device.code.is_empty()).then_some(device.code.as_str()),
                    seconds_left: device.shown_seconds,
                    link: device.browser_failed.then_some(device.uri.as_str()),
                    copied: device.copied,
                };
                cloud::sign_in_code(t, step, |cells| {
                    cells
                        .role("button")
                        .label(tr("Copy code"))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut S, _: &mut Tx| copy_code(s))
                })
            }
        },
        Step::Connected { email, .. } => {
            cloud::sign_in_connected(email, tr("Uploading your capture…"))
        }
    };
    modal_card::<S>(t, "signin-modal", card)
}

pub(crate) fn limit_card<S: ModalHost>(card_state: &LimitCard, t: &Theme) -> El {
    let card = cloud::limit(&card_state.limit, card_state.almost);
    modal_card::<S>(t, "limit-modal", card)
}

fn open_link(url: &str, failure: &str) {
    if let Err(error) = crate::utils::open::open_url(url) {
        crate::utils::notify::desktop_notification(&tr(failure), &error);
    }
}
