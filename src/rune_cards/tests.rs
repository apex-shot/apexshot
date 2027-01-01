//! Clicks through each card in a headless window, with everything it would do
//! outside the window recorded instead.

use std::cell::{Cell, RefCell};

use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Shell};

use super::window::{escape_closes, Appearance};
use super::{ai_names, cloud_limit, sign_in, studio};
#[cfg(not(target_os = "windows"))]
use super::{display_picker, update};
use crate::ai_names::CardKind;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::cloud::upload::{CloudLimit, CloudLimitKind};
use crate::rune_ui::card::WIDTH;
use crate::studio_entitlement::StudioEntitlementError;
#[cfg(not(target_os = "windows"))]
use crate::update::UpdateInfo;
#[cfg(not(target_os = "windows"))]
use crate::update_window::download::{Downloaded, Event as DownloadEvent};
#[cfg(not(target_os = "windows"))]
use crate::update_window::install::{InstallEvent, InstallMethod, Installed, PackageFormat};
#[cfg(not(target_os = "windows"))]
use crate::update_window::release::{ReleaseAsset, SelectedAssets};
#[cfg(not(target_os = "windows"))]
use crate::update_window::running::{OpenWork, RunningWindow};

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
    let state = sign_in::State::new(purpose, sign_in_services(), Appearance::fixed(true));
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
    window.click("signin-connect");
    assert_eq!(
        done(),
        ["begin", "open https://example.com/device?code=ABCD"]
    );
    assert!(window.shows("signin-code") && window.shows("signin-copy"));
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
    window.click("signin-not-now");
    assert!(window.closed());
    assert!(!window.rt.state.connected.get());
    assert!(done().is_empty());
}

#[test]
fn taking_up_the_invitation_is_counted() {
    let mut window = signing_in(sign_in::Purpose::Nudge);
    assert!(window.reads("Copied. Want a link instead?"));
    window.click("signin-connect");
    assert_eq!(done()[..2], ["invited", "begin"]);
}

#[test]
fn connect_asks_for_a_code_straight_away() {
    let window = signing_in(sign_in::Purpose::Connect);
    assert_eq!(done()[0], "begin");
    assert!(window.shows("signin-code"));
}

#[test]
fn the_code_can_be_copied_and_the_page_reopened() {
    AUTHORIZE_AFTER.set(u32::MAX);
    let mut window = signing_in(sign_in::Purpose::Connect);
    window.click("signin-copy");
    assert!(done().contains(&"copy ABCD-EFGH".to_string()));
    assert!(window.reads("Copied"));
    window.advance(1.6);
    assert!(window.reads("Copy code"));
    window.click("signin-open");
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
    window.click("signin-open");
    assert!(window.shows("signin-code"));
    assert_eq!(done().iter().filter(|what| *what == "begin").count(), 2);
}

#[test]
fn a_server_that_cannot_be_reached_is_said_and_can_be_retried() {
    OFFLINE.set(true);
    let mut window = signing_in(sign_in::Purpose::Connect);
    assert!(window.reads("Not connected"));
    OFFLINE.set(false);
    window.click("signin-open");
    assert!(window.shows("signin-code"));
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
        Appearance::fixed(true),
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
        appearance: Appearance::fixed(true),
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
        appearance: Appearance::fixed(true),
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
    for key in ["limit-go-pro", "limit-manage", "limit-keep"] {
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

/// How the fake installer ends.
#[cfg(not(target_os = "windows"))]
#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Installed,
    Cancelled,
    /// Still going.
    Never,
}

#[cfg(not(target_os = "windows"))]
thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static OPEN_EDITOR: Cell<bool> = const { Cell::new(false) };
    /// A window that will not close.
    static STUCK: Cell<bool> = const { Cell::new(false) };
    static HOLD_DOWNLOAD: Cell<bool> = const { Cell::new(false) };
    static ENDS: Cell<Ends> = const { Cell::new(Ends::Installed) };
}

#[cfg(not(target_os = "windows"))]
fn asset(name: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.into(),
        browser_download_url: String::new(),
        size: 45_000_000,
    }
}

#[cfg(not(target_os = "windows"))]
fn update_services() -> update::Services {
    update::Services {
        assets: |_, _| {
            did("assets");
            if OFFLINE.get() {
                return Err("Could not check the release: offline".into());
            }
            Ok(SelectedAssets {
                package: asset("apexshot.deb"),
                checksums: asset("SHA256SUMS"),
                extension: None,
            })
        },
        download: |_, _, report| {
            did("download");
            report(DownloadEvent::Progress {
                received: 9_000_000,
                total: Some(45_000_000),
                bytes_per_second: 1_000_000.0,
            });
            if HOLD_DOWNLOAD.get() {
                return;
            }
            report(DownloadEvent::Verifying);
            report(DownloadEvent::Finished(Downloaded {
                package: "apexshot.deb".into(),
                package_name: "apexshot.deb".into(),
                extension: None,
            }));
        },
        install: |_, report| {
            did("install");
            report(InstallEvent::Status("Unpacking".into()));
            match ENDS.get() {
                Ends::Installed => {
                    report(InstallEvent::Finished(Installed { extension: None }));
                }
                Ends::Cancelled => report(InstallEvent::Cancelled),
                Ends::Never => {}
            }
        },
        size: |_| 45_000_000,
        gnome: || false,
        recording: || RECORDING.get(),
        open_work: || {
            if OPEN_EDITOR.get() {
                vec!["Image editor".into()]
            } else {
                Vec::new()
            }
        },
        windows: || {
            if !OPEN_EDITOR.get() {
                return Vec::new();
            }
            vec![RunningWindow {
                pid: 42,
                kind: OpenWork::ImageEditor,
                reopen: vec!["edit".into(), "a.png".into()],
            }]
        },
        close: |pids| {
            did("close");
            if STUCK.get() {
                pids.to_vec()
            } else {
                Vec::new()
            }
        },
        reopen: |commands| {
            if !commands.is_empty() {
                did(format!("reopen {}", commands.len()));
            }
        },
        restart: |_| did("restart"),
        terminal: || {
            did("terminal");
            Ok(())
        },
        snooze: |_| did("snooze"),
        open: |url| {
            did(format!("open {url}"));
            true
        },
        spawn: |job| job(),
    }
}

#[cfg(not(target_os = "windows"))]
fn updating(method: InstallMethod) -> Window<update::State> {
    let state = update::State::new(
        UpdateInfo {
            version: "9.9.9".into(),
            release_url: "https://example.com/releases".into(),
            studio_release_timestamp: None,
            studio_key_fingerprint: None,
        },
        method,
        true,
        update_services(),
        Appearance::fixed(true),
    );
    let mut window = Window::open(state, update::view);
    window.rt.poll = Some(update::poll);
    window.rt.on_key = Some(update::on_key);
    window
        .rt
        .update(|s, _| update::ready(s, std::sync::Arc::new(|| {})));
    window.advance(0.1);
    window
}

#[cfg(not(target_os = "windows"))]
fn native() -> Window<update::State> {
    updating(InstallMethod::PackageKit(PackageFormat::Deb))
}

#[cfg(not(target_os = "windows"))]
fn downloaded() -> Window<update::State> {
    let mut window = native();
    window.click("primary");
    assert_eq!(window.rt.state.page, update::Page::Ready);
    DONE.with_borrow_mut(Vec::clear);
    window
}

#[cfg(not(target_os = "windows"))]
#[test]
fn an_update_downloads_installs_and_restarts() {
    let mut window = native();
    window.click("notes");
    window.click("primary");
    assert!(window.reads("Update ready"));
    window.click("install");
    assert!(window.reads("ApexShot is up to date"));
    window.click("restart");
    assert!(window.closed());
    assert_eq!(
        done(),
        [
            "assets",
            "open https://example.com/releases",
            "download",
            "install",
            "restart"
        ]
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn open_editors_are_closed_first_and_reopened_after() {
    let mut window = downloaded();
    OPEN_EDITOR.set(true);
    window.click("install");
    assert!(window.reads("Your work will reopen"));
    assert!(window.reads("Image editor"));
    window.click("close-and-install");
    assert!(window.reads("Your windows will reopen with your edits."));
    window.click("later");
    assert!(window.closed());
    assert_eq!(done(), ["close", "install", "reopen 1", "snooze"]);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_window_that_will_not_close_stops_the_install_without_losing_the_download() {
    let mut window = downloaded();
    OPEN_EDITOR.set(true);
    STUCK.set(true);
    window.click("install");
    window.click("close-and-install");
    assert!(window.reads("An export is still running. Let it finish, then try again."));
    window.click("retry");
    assert_eq!(window.rt.state.page, update::Page::Ready);
    assert_eq!(done(), ["close"]);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_recording_holds_the_install_until_it_stops() {
    let mut window = downloaded();
    RECORDING.set(true);
    window.click("install");
    assert!(window.reads("Finish your recording first"));
    window.click("install");
    assert!(done().is_empty(), "the button waits for the recording");
    RECORDING.set(false);
    window.advance(1.2);
    window.click("install");
    assert_eq!(done(), ["install"]);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_cancelled_password_prompt_leaves_the_download_ready() {
    let mut window = downloaded();
    ENDS.set(Ends::Cancelled);
    window.click("install");
    assert!(window.reads("Installation was cancelled."));
    assert_eq!(window.rt.state.page, update::Page::Ready);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_release_that_cannot_be_read_can_be_asked_for_again() {
    OFFLINE.set(true);
    let mut window = native();
    assert!(window.reads("Update failed"));
    OFFLINE.set(false);
    window.click("retry");
    assert_eq!(window.rt.state.page, update::Page::Available);
    window.click("primary");
    assert_eq!(window.rt.state.page, update::Page::Ready);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_download_can_be_cancelled_and_escape_does_not_end_it() {
    HOLD_DOWNLOAD.set(true);
    let mut window = native();
    window.click("primary");
    assert!(window.reads("Downloading update"));
    assert!(window.reads("9.00 MB / 45.00 MB"));
    window.press(Key::Escape);
    assert!(!window.closed());
    window.click("cancel");
    assert!(window.closed());
    assert_eq!(done().last().map(String::as_str), Some("snooze"));
}

#[cfg(not(target_os = "windows"))]
#[test]
fn escape_does_not_leave_an_install_half_way() {
    let mut window = downloaded();
    ENDS.set(Ends::Never);
    window.click("install");
    assert!(window.reads("Unpacking"));
    window.press(Key::Escape);
    assert!(!window.closed());
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_source_install_hands_over_to_the_terminal_updater() {
    let mut window = updating(InstallMethod::Terminal);
    window.click("primary");
    assert!(window.closed());
    assert_eq!(done(), ["terminal", "snooze"]);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_managed_install_says_why_and_offers_no_update() {
    let mut window = updating(InstallMethod::Unsupported("Managed by Nix.".into()));
    assert!(window.reads("Managed by Nix."));
    window.click("primary");
    assert!(!window.closed());
    window.click("later");
    assert!(window.closed());
    assert_eq!(done(), ["snooze"]);
}

#[cfg(not(target_os = "windows"))]
fn picker() -> (
    Window<display_picker::State>,
    std::rc::Rc<Cell<Option<display_picker::Outcome>>>,
) {
    let screen = |name: &str, width| display_picker::Screen {
        name: name.into(),
        width,
        height: 1440,
        primary: false,
    };
    let state = display_picker::State::new(
        vec![
            screen("DP-1", 2560),
            screen("DP-2", 1920),
            screen("HDMI-A-1", 1920),
        ],
        Appearance::fixed(true),
    );
    let outcome = std::rc::Rc::clone(&state.outcome);
    let mut window = Window::open(state, display_picker::view);
    window.rt.on_key = Some(display_picker::on_key);
    (window, outcome)
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_display_is_picked_by_click_number_or_arrows() {
    use display_picker::Outcome;

    let (mut window, outcome) = picker();
    window.click("display-2");
    assert_eq!(outcome.get(), Some(Outcome::Chosen(1)));

    let (mut window, outcome) = picker();
    window.press(Key::Text("9".into()));
    assert_eq!(outcome.get(), None, "there is no ninth display");
    window.press(Key::Text("3".into()));
    assert_eq!(outcome.get(), Some(Outcome::Chosen(2)));

    let (mut window, outcome) = picker();
    for key in [Key::Left, Key::Right, Key::Right, Key::Right, Key::Enter] {
        window.press(key);
    }
    assert_eq!(outcome.get(), Some(Outcome::Chosen(2)));

    let (mut window, outcome) = picker();
    window.press(Key::Text(" ".into()));
    assert_eq!(outcome.get(), Some(Outcome::Chosen(0)));

    let (mut window, outcome) = picker();
    window.click("close");
    assert_eq!(outcome.get(), Some(Outcome::Cancelled));

    let (mut window, outcome) = picker();
    window.press(Key::Escape);
    assert_eq!(outcome.get(), Some(Outcome::Cancelled));
}

/// The Windows update card: its own fakes, and the GTK window's install steps.
#[cfg(target_os = "windows")]
mod windows_update {
    use std::cell::{Cell, RefCell};

    use super::{did, done, Key, Window, DONE};
    use crate::rune_cards::update;
    use crate::rune_cards::window::Appearance;
    use crate::update::open_windows::{self, OpenWindow, WindowKind};
    use crate::update::rune_platform::{
        download, DownloadEvent, Downloaded, Effects, InstallMethod, Services,
    };
    use crate::update::Release;

    thread_local! {
        static OPEN: RefCell<Vec<OpenWindow>> = const { RefCell::new(Vec::new()) };
        /// A window that will not close.
        static STAYS: Cell<Option<u32>> = const { Cell::new(None) };
        static NO_INSTALLER: Cell<bool> = const { Cell::new(false) };
        static HOLD_DOWNLOAD: Cell<bool> = const { Cell::new(false) };
    }

    fn open_window(pid: u32, kind: WindowKind, busy: bool) -> OpenWindow {
        OpenWindow {
            pid,
            kind,
            reopen: vec!["apexshot.exe".into()],
            busy,
        }
    }

    fn services() -> Services {
        Services {
            download: |release, _, report| {
                did("download");
                report(DownloadEvent::Progress {
                    received: 9_000_000,
                    total: release.asset_size,
                    bytes_per_second: 1_000_000.0,
                });
                if HOLD_DOWNLOAD.get() {
                    return;
                }
                report(DownloadEvent::Finished(Downloaded {
                    package: release.asset_name.clone().into(),
                    package_name: release.asset_name,
                }));
            },
            size: |_| 45_000_000,
            recording: || false,
            open_work: || open_windows::summary(&OPEN.with_borrow(Clone::clone)),
            install: Effects {
                open: || OPEN.with_borrow(Clone::clone),
                close: |_| {
                    did("close");
                    STAYS.get().into_iter().collect()
                },
                reopen: |commands| {
                    if !commands.is_empty() {
                        did(format!("reopen {}", commands.len()));
                    }
                },
                launch: |_| {
                    if NO_INSTALLER.get() {
                        return Err(std::io::Error::other("missing"));
                    }
                    did("launch");
                    Ok(7)
                },
                watch: |_, commands| did(format!("watch {}", commands.len())),
            },
            snooze: |_| did("snooze"),
            open: |url| {
                did(format!("open {url}"));
                true
            },
            spawn: |job| job(),
        }
    }

    fn updating() -> Window<update::State> {
        let release = Release {
            version: "9.9.9".into(),
            asset_name: "ApexShot-9.9.9-setup.exe".into(),
            asset_url: "https://example.com/ApexShot-9.9.9-setup.exe".into(),
            asset_size: Some(45_000_000),
            release_url: Some("https://example.com/releases".into()),
        };
        let state = update::State::new(
            release.into(),
            InstallMethod,
            false,
            services(),
            Appearance::fixed(true),
        );
        let mut window = Window::open(state, update::view);
        window.rt.poll = Some(update::poll);
        window.rt.on_key = Some(update::on_key);
        window
            .rt
            .update(|s, _| update::ready(s, std::sync::Arc::new(|| {})));
        window.advance(0.1);
        window
    }

    fn downloaded() -> Window<update::State> {
        let mut window = updating();
        window.click("primary");
        assert_eq!(window.rt.state.page, update::Page::Ready);
        DONE.with_borrow_mut(Vec::clear);
        window
    }

    #[test]
    fn the_installer_is_downloaded_then_takes_over() {
        let mut window = updating();
        assert!(window.reads(&download::format_bytes(45_000_000)));
        window.click("notes");
        window.click("primary");
        assert!(window.reads("Update ready"));
        window.click("install");
        assert!(window.closed());
        assert_eq!(
            done(),
            [
                "open https://example.com/releases",
                "download",
                "launch",
                "watch 0",
                "snooze"
            ]
        );
    }

    #[test]
    fn an_export_holds_the_install_and_keeps_the_download() {
        let mut window = downloaded();
        OPEN.set(vec![open_window(42, WindowKind::VideoEditor, true)]);
        window.click("install");
        assert!(window.reads("An export is still running. Let it finish, then try again."));
        window.click("retry");
        assert_eq!(window.rt.state.page, update::Page::Ready);
        assert!(done().is_empty(), "nothing is closed or started");
    }

    #[test]
    fn open_windows_close_first_and_the_watcher_reopens_them() {
        let mut window = downloaded();
        OPEN.set(vec![
            open_window(42, WindowKind::ImageEditor, false),
            open_window(43, WindowKind::Settings, false),
        ]);
        window.click("install");
        assert!(window.reads("Your work will reopen"));
        assert!(window.reads("Image editor"));
        window.click("close-and-install");
        assert!(window.closed());
        assert_eq!(done(), ["close", "launch", "watch 2", "snooze"]);
    }

    #[test]
    fn an_export_started_while_the_windows_are_listed_holds_the_install() {
        let mut window = downloaded();
        OPEN.set(vec![open_window(42, WindowKind::VideoEditor, false)]);
        window.click("install");
        OPEN.set(vec![open_window(42, WindowKind::VideoEditor, true)]);
        window.click("close-and-install");
        assert!(window.reads("An export is still running. Let it finish, then try again."));
        assert!(done().is_empty(), "the exporting window is left alone");
    }

    #[test]
    fn a_window_that_will_not_close_calls_the_install_off() {
        let mut window = downloaded();
        OPEN.set(vec![
            open_window(42, WindowKind::ImageEditor, false),
            open_window(43, WindowKind::Settings, false),
        ]);
        STAYS.set(Some(42));
        window.click("install");
        window.click("close-and-install");
        assert!(window.reads("ApexShot could not close every window. Close them, then try again."));
        window.click("retry");
        assert_eq!(window.rt.state.page, update::Page::Ready);
        assert_eq!(done(), ["close", "reopen 1"]);
    }

    #[test]
    fn an_installer_that_will_not_start_brings_the_windows_back() {
        let mut window = downloaded();
        OPEN.set(vec![open_window(42, WindowKind::ImageEditor, false)]);
        NO_INSTALLER.set(true);
        window.click("install");
        window.click("close-and-install");
        assert!(window.reads("Could not start the installer: missing"));
        assert!(!window.closed());
        assert_eq!(done(), ["close", "reopen 1"]);
    }

    #[test]
    fn a_download_can_be_cancelled_and_escape_does_not_end_it() {
        HOLD_DOWNLOAD.set(true);
        let mut window = updating();
        window.click("primary");
        assert!(window.reads("Downloading update"));
        window.press(Key::Escape);
        assert!(!window.closed());
        window.click("cancel");
        assert!(window.closed());
        assert_eq!(done().last().map(String::as_str), Some("snooze"));
    }
}
