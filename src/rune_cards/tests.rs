//! Clicks through each card in a headless window, with everything it would do
//! outside the window recorded instead.

use std::cell::{Cell, RefCell};

use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Shell};

use super::card::WIDTH;
use super::window::{escape_closes, Appearance};
use super::{ai_names, cloud_limit, sign_in, studio};
use crate::ai_names::CardKind;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::cloud::upload::{CloudLimit, CloudLimitKind};
use crate::studio_entitlement::StudioEntitlementError;

// The fakes run on the test's own thread, so each test sees only its own.
thread_local! {
    /// What the card did, in order.
    static DONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OFFLINE: Cell<bool> = const { Cell::new(false) };
    static POLLS: Cell<u32> = const { Cell::new(0) };
    static AUTHORIZE_AFTER: Cell<u32> = const { Cell::new(2) };
}

fn did(what: impl Into<String>) {
    DONE.with_borrow_mut(|done| done.push(what.into()));
}

fn done() -> Vec<String> {
    DONE.with_borrow(Clone::clone)
}

/// A headless card window.
struct Window<S: 'static> {
    rt: Runtime<S>,
}

impl<S: 'static> Window<S> {
    fn open(state: S, view: fn(&S, &mut Cx<S>) -> El) -> Self {
        let mut rt = Runtime::new(state, view, (WIDTH, 640.0), Env::new(true, 1.0));
        rt.on_key = Some(escape_closes::<S>);
        rt.frame(0.0);
        let mut window = Self { rt };
        window.advance(0.1);
        window
    }

    fn advance(&mut self, seconds: f64) {
        let mut left = seconds;
        while left > 1e-9 {
            let step = left.min(0.05);
            self.rt.frame(step);
            left -= step;
        }
    }

    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.advance(0.1);
    }

    fn press(&mut self, key: Key) {
        self.rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        self.advance(0.05);
    }

    fn shows(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|element| !element.exiting && element.key.as_deref() == Some(key))
    }

    fn reads(&self, wanted: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|element| !element.exiting && element.text.as_deref() == Some(wanted))
    }

    fn closed(&mut self) -> bool {
        self.rt.take_shell_request() == Some(Shell::Close)
    }
}

fn sign_in_services() -> sign_in::Services {
    sign_in::Services {
        begin: || {
            did("begin");
            if OFFLINE.get() {
                return Err(LoginError::HttpRequest("offline".into()));
            }
            Ok(DeviceLogin {
                device_code: "device".into(),
                user_code: "ABCD-EFGH".into(),
                verification_uri: "https://example.com/device".into(),
                verification_uri_complete: Some("https://example.com/device?code=ABCD".into()),
                interval_secs: 1,
                expires_in_secs: 30,
            })
        },
        poll: |_| {
            POLLS.set(POLLS.get() + 1);
            if POLLS.get() < AUTHORIZE_AFTER.get() {
                return Ok(None);
            }
            Ok(Some(CloudAccount {
                email: "someone@example.com".into(),
                tier: "free".into(),
            }))
        },
        open: |url| {
            did(format!("open {url}"));
            true
        },
        copy: |text| {
            did(format!("copy {text}"));
            true
        },
        invited: || did("invited"),
        announce: || did("announce"),
        spawn: |job| job(),
    }
}

fn signing_in(purpose: sign_in::Purpose) -> Window<sign_in::State> {
    let state = sign_in::State::new(purpose, sign_in_services(), Appearance::dark());
    let mut window = Window::open(state, sign_in::view);
    window.rt.poll = Some(sign_in::poll);
    window
        .rt
        .update(|s, _| sign_in::ready(s, std::sync::Arc::new(|| {})));
    window.advance(0.1);
    window
}

#[test]
fn an_upload_asks_for_a_code_only_when_told_to_and_closes_once_connected() {
    let mut window = signing_in(sign_in::Purpose::Upload);
    assert!(done().is_empty(), "nothing is asked before the button");
    window.click("primary");
    assert_eq!(
        done(),
        ["begin", "open https://example.com/device?code=ABCD"]
    );
    assert!(window.shows("code") && window.shows("copy"));
    window.advance(2.0);
    assert!(window.reads("Connected as someone@example.com"));
    assert!(window.reads("Uploading your capture…"));
    assert!(window.rt.state.connected.get());
    assert_eq!(done().last().map(String::as_str), Some("announce"));
    assert!(!window.closed(), "the card stays long enough to be read");
    window.advance(1.6);
    assert!(window.closed());
    let asked = POLLS.get();
    window.advance(3.0);
    assert_eq!(POLLS.get(), asked, "a connected card stops asking");
}

#[test]
fn not_now_closes_without_asking_for_a_code() {
    let mut window = signing_in(sign_in::Purpose::Upload);
    window.click("not-now");
    assert!(window.closed());
    assert!(!window.rt.state.connected.get());
    assert!(done().is_empty());
}

#[test]
fn taking_up_the_invitation_is_counted() {
    let mut window = signing_in(sign_in::Purpose::Nudge);
    assert!(window.reads("Copied. Want a link instead?"));
    window.click("primary");
    assert_eq!(done()[..2], ["invited", "begin"]);
}

#[test]
fn connect_asks_for_a_code_straight_away() {
    let window = signing_in(sign_in::Purpose::Connect);
    assert_eq!(done()[0], "begin");
    assert!(window.shows("code"));
}

#[test]
fn the_code_can_be_copied_and_the_page_reopened() {
    AUTHORIZE_AFTER.set(u32::MAX);
    let mut window = signing_in(sign_in::Purpose::Connect);
    window.click("copy");
    assert!(done().contains(&"copy ABCD-EFGH".to_string()));
    assert!(window.reads("Copied"));
    window.advance(1.6);
    assert!(window.reads("Copy code"));
    window.click("primary");
    let opened = done()
        .iter()
        .filter(|what| what.starts_with("open "))
        .count();
    assert_eq!(opened, 2);
}

#[test]
fn a_code_that_expires_offers_a_new_one() {
    AUTHORIZE_AFTER.set(u32::MAX);
    let mut window = signing_in(sign_in::Purpose::Connect);
    window.advance(30.5);
    assert!(window.reads("This code expired. Try again to get a new one."));
    let asked = POLLS.get();
    window.advance(3.0);
    assert_eq!(POLLS.get(), asked, "an expired code is not asked about");
    window.click("primary");
    assert!(window.shows("code"));
    assert_eq!(done().iter().filter(|what| *what == "begin").count(), 2);
}

#[test]
fn a_server_that_cannot_be_reached_is_said_and_can_be_retried() {
    OFFLINE.set(true);
    let mut window = signing_in(sign_in::Purpose::Connect);
    assert!(window.reads("Not connected"));
    OFFLINE.set(false);
    window.click("primary");
    assert!(window.shows("code"));
}

fn offer() -> Window<studio::State> {
    let services = studio::Services {
        buy: || did("buy"),
        activate: |token| {
            did(format!("activate {token}"));
            if token == "good" {
                Ok(())
            } else {
                Err(StudioEntitlementError::InvalidEntitlement)
            }
        },
    };
    let state = studio::State::new(
        "Unlock ApexShot Studio".into(),
        "Tools.".into(),
        services,
        Appearance::dark(),
    );
    Window::open(state, studio::view)
}

#[test]
fn the_offer_opens_the_studio_page_once_and_closes() {
    let mut window = offer();
    window.click("upgrade");
    assert_eq!(done(), ["buy"]);
    assert!(window.closed());
}

#[test]
fn a_license_is_pasted_refused_then_accepted() {
    let mut window = offer();
    assert!(!window.shows("license-input"));
    window.click("license");
    assert!(window.shows("license-input"));
    for character in "bad".chars() {
        window.press(Key::Text(character.to_string()));
    }
    window.click("activate");
    assert!(window.shows("license-refused"));
    assert!(!window.closed());
    window.click("license-input");
    for _ in 0..3 {
        window.press(Key::Backspace);
    }
    for character in "good".chars() {
        window.press(Key::Text(character.to_string()));
    }
    assert!(
        !window.shows("license-refused"),
        "typing clears the refusal"
    );
    window.press(Key::Enter);
    assert_eq!(done(), ["activate bad", "activate good"]);
    assert!(window.closed());
}

#[test]
fn escape_and_the_close_button_leave_without_buying() {
    let mut window = offer();
    window.press(Key::Escape);
    assert!(window.closed());
    let mut window = offer();
    window.click("close");
    assert!(window.closed());
    assert!(done().is_empty());
}

fn names(kind: CardKind) -> Window<ai_names::State> {
    let state = ai_names::State {
        appearance: Appearance::dark(),
        services: ai_names::Services {
            buy: || did("buy"),
            set_up: || did("set up"),
        },
        kind,
        named: 3,
        studio: false,
    };
    Window::open(state, ai_names::view)
}

#[test]
fn each_ai_names_card_leads_where_it_says() {
    let mut window = names(CardKind::TryAiNames);
    window.click("primary");
    assert!(window.closed());
    let mut window = names(CardKind::TrialEnded);
    window.click("primary");
    assert!(window.closed());
    let mut window = names(CardKind::TrialEnded);
    window.click("not-now");
    assert!(window.closed());
    assert_eq!(done(), ["set up", "buy"]);
}

fn full(kind: CloudLimitKind) -> Window<cloud_limit::State> {
    let state = cloud_limit::State {
        appearance: Appearance::dark(),
        services: cloud_limit::Services {
            upgrade: || did("upgrade"),
            manage: || did("manage"),
        },
        limit: CloudLimit {
            kind,
            message: String::new(),
            used: Some(10),
            max: Some(10),
            resets_at: None,
        },
        almost: false,
    };
    Window::open(state, cloud_limit::view)
}

#[test]
fn a_full_account_offers_more_room_or_tidying_up() {
    for key in ["upgrade", "manage", "keep"] {
        let mut window = full(CloudLimitKind::Storage);
        window.click(key);
        assert!(window.closed(), "{key}");
    }
    assert_eq!(done(), ["upgrade", "manage"]);
    let window = full(CloudLimitKind::MonthlyUploads);
    assert!(
        !window.shows("manage"),
        "deleting does not free a month's uploads"
    );
}
