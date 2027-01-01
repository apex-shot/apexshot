use std::cell::{Cell, RefCell};

use rune::{Env, Runtime};

use super::*;
use crate::capture::editor::window::icon_names::custom;

#[derive(Clone, Copy)]
enum Answer {
    Pending,
    Approve,
    Deny,
}

// The fakes run on the test's own thread, so each test sees only its own.
thread_local! {
    static LOGGED_IN: Cell<bool> = const { Cell::new(false) };
    static ANSWER: Cell<Answer> = const { Cell::new(Answer::Pending) };
    static LOGINS: Cell<u32> = const { Cell::new(0) };
    static POLLS: Cell<u32> = const { Cell::new(0) };
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static BROWSER_FAILS: Cell<bool> = const { Cell::new(false) };
    static SCREENSHOTS: Cell<u32> = const { Cell::new(0) };
    static FINISHES: Cell<u32> = const { Cell::new(0) };
    static SAVE_FAILS: Cell<bool> = const { Cell::new(false) };
}

fn config() -> AppConfig {
    let mut config = AppConfig {
        ui_language: "en".into(),
        ..AppConfig::default()
    };
    if LOGGED_IN.get() {
        config.cloud_api_token = "token".into();
        config.cloud_user_email = "tester@example.com".into();
        config.cloud_plan_tier = "pro".into();
    }
    config
}

fn login() -> Result<DeviceLogin, LoginError> {
    LOGINS.set(LOGINS.get() + 1);
    Ok(DeviceLogin {
        device_code: "device".into(),
        user_code: "WXYZ-4821".into(),
        verification_uri: "https://example.invalid/device".into(),
        verification_uri_complete: Some("https://example.invalid/device?code=WXYZ".into()),
        interval_secs: 5,
        expires_in_secs: 600,
    })
}

fn answer(_: &str) -> Result<Option<CloudAccount>, LoginError> {
    POLLS.set(POLLS.get() + 1);
    match ANSWER.get() {
        Answer::Pending => Ok(None),
        Answer::Approve => Ok(Some(CloudAccount {
            email: "tester@example.com".into(),
            tier: "pro".into(),
        })),
        Answer::Deny => Err(LoginError::Denied),
    }
}

fn fakes() -> Services {
    Services {
        config,
        spawn: |job| job(),
        begin_login: login,
        poll_login: answer,
        on_connected: || LOGGED_IN.set(true),
        open_url: |url| {
            if BROWSER_FAILS.get() {
                return Err("no browser".into());
            }
            OPENED.with_borrow_mut(|opened| opened.push(url.to_string()));
            Ok(())
        },
        test_screenshot: || SCREENSHOTS.set(SCREENSHOTS.get() + 1),
        finish: || {
            if SAVE_FAILS.get() {
                return Err(std::io::Error::other("read-only"));
            }
            FINISHES.set(FINISHES.get() + 1);
            Ok(())
        },
    }
}

/// A headless window.
struct Window {
    rt: Runtime<State>,
}

impl Window {
    fn open(cloud_connect: bool) -> Self {
        Self::sized(cloud_connect, (WIDTH, HEIGHT))
    }

    fn sized(cloud_connect: bool, size: (f32, f32)) -> Self {
        let mut state = State::new(fakes(), cloud_connect);
        // What the app's setup hook does once the window can be woken.
        state.request_login();
        let mut rt = Runtime::new(state, view::view, size, Env::new(true, 1.0));
        rt.poll = Some(poll);
        let mut window = Self { rt };
        window.rt.frame(0.0);
        window
    }

    fn advance(&mut self, seconds: f64) {
        let mut left = seconds;
        while left > 0.0 {
            let step = left.min(0.05);
            self.rt.frame(step);
            left -= step;
        }
    }

    /// Press `key` and let the change and its entrance finish.
    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.advance(2.2);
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

    fn opacity(&self, key: &str) -> f32 {
        self.rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is on screen"))
            .opacity
    }
}

#[test]
fn the_steps_walk_forward_and_back_and_finish() {
    let mut window = Window::open(false);
    window.advance(2.2);
    assert!(window.reads("Welcome to ApexShot"));
    assert!(!window.shows("back"));

    window.click("get-started");
    assert_eq!(window.rt.state.step, OnboardingStep::HowToUse);
    assert!(window.reads("Area capture"));
    assert!(window.reads("Shift"));

    window.click("continue");
    assert!(window.reads("Share captures as links"));
    window.click("back");
    assert_eq!(window.rt.state.step, OnboardingStep::HowToUse);
    window.click("continue");

    window.click("skip");
    assert!(window.reads("Browser Extension"));
    window.click("skip");
    assert!(window.reads("You're all set!"));
    assert_eq!(FINISHES.get(), 0);

    window.rt.click("finish");
    assert_eq!(FINISHES.get(), 1);
}

#[test]
fn a_replaced_page_fades_out_and_leaves() {
    let mut window = Window::open(false);
    window.advance(2.2);
    window.rt.click("get-started");
    window.advance(0.1);
    assert!(
        window.rt.elements().iter().any(|element| element.exiting),
        "the old page is still fading"
    );
    window.advance(1.0);
    assert!(window.rt.elements().iter().all(|element| !element.exiting));
    assert!(!window.shows("get-started"));
}

#[test]
fn welcome_arrives_in_turn() {
    let mut window = Window::open(false);
    window.advance(0.2);
    assert_eq!(window.opacity("get-started"), 0.0);
    assert_eq!(window.opacity("note"), 0.0);
    window.advance(2.0);
    assert_eq!(window.opacity("get-started"), 1.0);
    assert_eq!(window.opacity("note"), 1.0);
    assert!(window.rt.state.settled);
}

#[test]
fn cloud_sign_in_polls_until_the_account_is_linked() {
    let mut window = Window::open(false);
    window.advance(2.2);
    window.click("get-started");
    window.click("continue");

    window.click("connect-cloud");
    assert_eq!(LOGINS.get(), 1);
    assert!(window.reads("WXYZ-4821"));
    assert!(window.reads("Waiting for you to authorize…"));
    assert!(window.reads("Code expires in 10 min"));
    assert_eq!(
        OPENED.with_borrow(Clone::clone),
        ["https://example.invalid/device?code=WXYZ"]
    );

    window.advance(5.0);
    let pending = POLLS.get();
    assert!(pending >= 1, "the server is asked on its interval");
    assert!(window.shows("code"));

    ANSWER.set(Answer::Approve);
    window.advance(6.0);
    assert!(POLLS.get() > pending);
    assert!(window.reads("You're connected"));
    assert!(window.reads("Pro plan"));
    assert!(window.reads("tester@example.com"));

    let settled = POLLS.get();
    window.advance(12.0);
    assert_eq!(POLLS.get(), settled, "a finished sign-in stops polling");
    window.click("continue");
    assert_eq!(window.rt.state.step, OnboardingStep::ChromeExtension);
}

#[test]
fn a_denied_sign_in_says_so_and_can_be_retried() {
    ANSWER.set(Answer::Deny);
    let mut window = Window::open(true);
    window.advance(6.0);
    assert!(window.reads("Authorization was denied in the browser."));
    assert!(window.shows("retry-connect"));
    assert!(!window.shows("link"));

    ANSWER.set(Answer::Pending);
    window.click("retry-connect");
    assert_eq!(LOGINS.get(), 2);
    assert!(window.reads("Waiting for you to authorize…"));
    assert!(!window.shows("retry-connect"));
}

#[test]
fn an_expired_code_ends_the_session() {
    let mut window = Window::open(true);
    window.advance(1.0);
    window.rt.frame(600.0);
    window.advance(0.2);
    assert!(window.reads("This code expired. Try again to get a new one."));
}

#[test]
fn leaving_the_sign_in_stops_it() {
    for leave in ["cancel-connect", "back"] {
        POLLS.set(0);
        let mut window = Window::open(true);
        window.advance(2.0);
        window.click(leave);
        window.advance(20.0);
        assert_eq!(POLLS.get(), 0, "{leave} ends the session");
        assert!(!window.shows("code"));
    }
}

#[test]
fn the_cloud_link_opens_sign_in_on_an_open_window() {
    let mut window = Window::open(false);
    window.advance(2.2);
    window
        .rt
        .update(|s, tx| open_link(s, "apexshot://cloud/connect", tx));
    window.advance(2.2);
    assert!(window.reads("WXYZ-4821"));
    assert_eq!(LOGINS.get(), 1);

    // A second link reuses the code on screen.
    window
        .rt
        .update(|s, tx| open_link(s, "apexshot://cloud/connect", tx));
    window.advance(0.5);
    assert_eq!(LOGINS.get(), 1);
}

#[test]
fn the_cloud_link_shows_a_linked_account_without_a_new_code() {
    LOGGED_IN.set(true);
    let mut window = Window::open(true);
    window.advance(2.2);
    assert!(window.reads("You're connected"));
    assert_eq!(LOGINS.get(), 0);
}

#[test]
fn copying_reports_and_then_resets() {
    let mut window = Window::open(true);
    window.advance(2.0);
    window.rt.click("copy-code");
    let write = window.rt.take_copy_request().expect("a clipboard write");
    assert_eq!(write.content().text(), "WXYZ-4821");
    window.rt.click("copy-link");
    let write = window.rt.take_copy_request().expect("a clipboard write");
    assert_eq!(
        write.content().text(),
        "https://example.invalid/device?code=WXYZ"
    );

    // The headless window has no clipboard to answer; report as it would.
    window
        .rt
        .update(|s, tx| s.report_copy(CopyButton::Code, true, tx));
    window.advance(0.1);
    assert!(window.reads("Copied"));
    assert!(window.reads("Copy link"));
    window.advance(COPIED_SECONDS + 0.2);
    assert!(window.reads("Copy code"));
}

#[test]
fn a_browser_that_will_not_open_is_reported_on_its_page() {
    BROWSER_FAILS.set(true);
    let mut window = Window::open(false);
    window.advance(2.2);
    window.click("get-started");
    window.click("continue");
    window.click("skip");
    window.click("get-extension");
    assert!(window.shows("browser-error"));
    window.click("back");
    window.click("skip");
    assert!(!window.shows("browser-error"));
}

#[test]
fn the_test_capture_button_takes_one() {
    let mut window = Window::open(false);
    window.advance(2.2);
    window.click("get-started");
    window.click("test-screenshot");
    assert_eq!(SCREENSHOTS.get(), 1);
}

#[test]
fn a_setup_that_cannot_be_saved_keeps_the_window_open() {
    SAVE_FAILS.set(true);
    let mut window = Window::open(false);
    window.advance(0.1);
    window.rt.update(|s, tx| s.go(OnboardingStep::Complete, tx));
    window.advance(2.2);
    window.click("finish");
    assert!(window.shows("save-error"));
    assert_eq!(FINISHES.get(), 0);
}

/// Every step fits the smallest window: nothing reaches the progress rail.
#[test]
fn every_view_clears_the_progress_rail() {
    let rail_clear = |window: &Window, view: &str| {
        let elements = window.rt.elements();
        let rail = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("progress"))
            .expect("the progress rail")
            .rect;
        for element in &elements {
            if element.exiting || element.role != "button" {
                continue;
            }
            let [_, y, _, height] = element.rect;
            assert!(
                y >= 0.0 && y + height <= rail[1],
                "{view}: {:?} spans {y}..{} and the rail starts at {}",
                element.key,
                y + height,
                rail[1]
            );
        }
    };
    let size = (PANE_WIDTH, MIN_HEIGHT);
    for logged_in in [false, true] {
        LOGGED_IN.set(logged_in);
        let mut window = Window::sized(false, size);
        for step in OnboardingStep::all() {
            window.rt.update(|s, tx| s.go(step, tx));
            window.advance(2.2);
            rail_clear(&window, &format!("{step:?}"));
        }
    }
    LOGGED_IN.set(false);
    let mut window = Window::sized(true, size);
    window.advance(2.2);
    rail_clear(&window, "sign-in");
}

#[test]
fn every_icon_rasterizes_from_the_app_bundle() {
    for name in [
        custom::APEXSHOT_CLOUD,
        custom::XBACKBONE,
        custom::OVERLAPPING_WINDOWS_SYMBOLIC,
        custom::SETTINGS_SYMBOLIC,
        custom::SCREENSHOOTER_SYMBOLIC,
        custom::ARROW2_TOP_RIGHT_SYMBOLIC,
        custom::SEARCH,
        custom::SEARCH_LIGHT,
        custom::CHECK_SYMBOLIC,
        custom::CHEVRON_LEFT_SYMBOLIC,
    ] {
        let pixels = art::rasterize(name, 0xff0000, 36).unwrap_or_else(|| panic!("{name}"));
        let (_, _, rgba) = pixels.to_rgba().expect("pixels");
        assert!(rgba.chunks(4).any(|pixel| pixel[3] > 0), "{name} is blank");
    }
}

/// Renders every view to PNGs for comparison with the GTK window:
/// `APEXSHOT_ONBOARDING_SNAPSHOTS=<dir> cargo test --features rune-onboarding
/// --lib snapshot_every_view -- --ignored`
#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_every_view() {
    use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};

    let Ok(directory) = std::env::var("APEXSHOT_ONBOARDING_SNAPSHOTS") else {
        return;
    };
    let shoot = |name: &str, dark: bool, rtl: bool, prepare: fn(&mut State, &mut Tx), at: f64| {
        let mut state = State::new(fakes(), false);
        state.rtl = rtl;
        let app = App::new(spec()).with_state(state);
        let config = HeadlessStepperConfig {
            size: Some((WIDTH, HEIGHT)),
            dark,
            ..Default::default()
        };
        let mut stepper = HeadlessStepper::new(app, config).expect("a headless window");
        stepper.step_frame().expect("the first frame");
        stepper.update(prepare);
        for _ in 0..(at * 60.0) as usize {
            stepper.step_frame().expect("a frame");
        }
        let frame = stepper.read_rgba_buffer().expect("pixels");
        image::save_buffer(
            std::path::Path::new(&directory).join(format!("{name}.png")),
            &frame.bytes,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .expect("a PNG");
    };
    let welcome: fn(&mut State, &mut Tx) = |_, _| {};
    let capturing: fn(&mut State, &mut Tx) = |s, tx| s.go(OnboardingStep::HowToUse, tx);
    let cloud: fn(&mut State, &mut Tx) = |s, tx| s.go(OnboardingStep::Cloud, tx);
    let connect: fn(&mut State, &mut Tx) = |s, tx| s.connect_from_link(tx);
    let extension: fn(&mut State, &mut Tx) = |s, tx| s.go(OnboardingStep::ChromeExtension, tx);
    let complete: fn(&mut State, &mut Tx) = |s, tx| s.go(OnboardingStep::Complete, tx);
    for (theme, dark) in [("dark", true), ("light", false)] {
        for (view, prepare) in [
            ("1-welcome", welcome),
            ("2-howto", capturing),
            ("3-cloud", cloud),
            ("4-connect", connect),
            ("4-ext", extension),
            ("5-done", complete),
        ] {
            shoot(&format!("{theme}-{view}"), dark, false, prepare, 2.5);
        }
    }
    shoot("rtl-2-howto", true, true, capturing, 2.5);
    shoot("entrance-welcome", true, false, welcome, 1.0);
}
