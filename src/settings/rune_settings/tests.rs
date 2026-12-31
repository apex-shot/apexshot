use std::cell::{Cell, RefCell};

use rune::{Env, Key, KeyEvent, Mods, Runtime, Shell};

use super::*;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::studio_entitlement::StudioStatus;

// The fakes run on the test's own thread, so each test sees only its own.
thread_local! {
    static DISK: RefCell<AppConfig> = RefCell::new(start_config());
    static FAIL_SAVE: Cell<bool> = const { Cell::new(false) };
    static SAVES: Cell<u32> = const { Cell::new(0) };
    /// Hotkeys, autostart and daemon, as the last save asked for them.
    static EFFECTS: Cell<(bool, bool, bool)> = const { Cell::new((false, false, false)) };
    static CUSTOM_SOUND: Cell<bool> = const { Cell::new(true) };
    static CAPTURES: Cell<u32> = const { Cell::new(0) };
    static CAPTURE_EXIT: Cell<i32> = const { Cell::new(0) };
    /// Each pause and resume of the global hotkeys.
    static SUPPRESSED: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static POLLS: Cell<u32> = const { Cell::new(0) };
    static UPLOADS: Cell<u32> = const { Cell::new(0) };
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OFFLINE: Cell<bool> = const { Cell::new(false) };
    static FETCHES: Cell<u32> = const { Cell::new(0) };
    static FACTS: RefCell<studio_page::Facts> = RefCell::new(licensed());
    static COPIED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A device with Studio active and the model installed.
fn licensed() -> studio_page::Facts {
    studio_page::Facts {
        status: StudioStatus::Active {
            updates_until: 1_800_000_000,
        },
        device_id: Some("device-1234".into()),
        has_key: true,
        trial_left: 0,
        supported: true,
        installed: true,
        model: "Qwen 2B",
        model_bytes: 1_300_000_000,
        examples: vec![("Inbox".into(), "Invoice from Northwind".into())],
        own: false,
    }
}

/// A free device that has not downloaded the model.
fn unlicensed() -> studio_page::Facts {
    studio_page::Facts {
        status: StudioStatus::NotActivated,
        has_key: false,
        trial_left: 3,
        installed: false,
        ..licensed()
    }
}

fn account() -> UsageSnapshot {
    serde_json::from_str(
        r#"{"email":"someone@example.com","tier":"pro",
            "usage":{"uploads":42,"storage_bytes":1610612736},
            "limits":{"max_uploads":-1,"max_storage_bytes":26843545600,"retention_days":90}}"#,
    )
    .unwrap()
}

fn signed_in() -> AppConfig {
    AppConfig {
        cloud_api_token: "token".into(),
        cloud_backend_url: "http://127.0.0.1:1".into(),
        cloud_user_email: "someone@example.com".into(),
        cloud_plan_tier: "pro".into(),
        ..start_config()
    }
}

fn start_config() -> AppConfig {
    AppConfig {
        ui_language: "en".into(),
        ui_theme: "dark".into(),
        quick_access_overlay_size: 1.2,
        ..AppConfig::default()
    }
}

fn disk() -> AppConfig {
    DISK.with_borrow(Clone::clone)
}

fn fakes() -> Services {
    Services {
        load: disk,
        apply: |config, state| {
            actions::persist_and_apply(
                state,
                config,
                |config| {
                    anyhow::ensure!(!FAIL_SAVE.get(), "the disk is full");
                    SAVES.set(SAVES.get() + 1);
                    DISK.set(config.clone());
                    Ok(())
                },
                |effects, _| {
                    EFFECTS.set((
                        effects.sync_hotkeys,
                        effects.sync_autostart,
                        effects.daemon_affected,
                    ));
                    Ok(())
                },
            )
            .map(|_| ())
        },
        desktop: || Desktop {
            custom_shutter_sound: CUSTOM_SOUND.get(),
            portal_only: false,
        },
        spawn: |job| job(),
        quick_capture: || {
            CAPTURES.set(CAPTURES.get() + 1);
            Some(CAPTURE_EXIT.get())
        },
        open_url: |url| OPENED.with_borrow_mut(|opened| opened.push(url.to_string())),
        copy: |text| {
            COPIED.with_borrow_mut(|copied| copied.push(text.to_string()));
            true
        },
        suppress_hotkeys: |suppressed| {
            SUPPRESSED.with_borrow_mut(|changes| changes.push(suppressed));
        },
        cloud: cloud_page::Services {
            begin_login: || {
                if OFFLINE.get() {
                    return Err(LoginError::HttpRequest("offline".into()));
                }
                Ok(DeviceLogin {
                    device_code: "device".into(),
                    user_code: "ABCD-EFGH".into(),
                    verification_uri: "https://example.com/device".into(),
                    verification_uri_complete: None,
                    interval_secs: 1,
                    expires_in_secs: 30,
                })
            },
            // Authorized on the second ask.
            poll_login: |_| {
                POLLS.set(POLLS.get() + 1);
                if POLLS.get() < 2 {
                    return Ok(None);
                }
                DISK.set(signed_in());
                Ok(Some(CloudAccount {
                    email: "someone@example.com".into(),
                    tier: "pro".into(),
                }))
            },
            logout: || {
                DISK.set(start_config());
                Ok(())
            },
            test_xbackbone: |config| {
                if config.xbackbone_url.starts_with("https://") {
                    Ok(())
                } else {
                    Err("Enter your instance URL first.".into())
                }
            },
            open_login: |url| {
                OPENED.with_borrow_mut(|opened| opened.push(url.to_string()));
                true
            },
            open_uploads: || {
                UPLOADS.set(UPLOADS.get() + 1);
                Ok(())
            },
        },
        studio: studio_page::Services {
            facts: || FACTS.with_borrow(Clone::clone),
            activate: |token| {
                if token == "good-key" {
                    FACTS.set(licensed());
                    Ok(())
                } else {
                    Err("That key is not valid.".into())
                }
            },
            license_key: || Some("the-key".into()),
            install: |progress, _| {
                progress(crate::ai_names::InstallProgress::Downloading { done: 1, total: 2 });
                FACTS.with_borrow_mut(|facts| facts.installed = true);
                Ok(())
            },
            benchmark: || Some(std::time::Duration::from_millis(900)),
            remove: || {
                FACTS.with_borrow_mut(|facts| facts.installed = false);
                Ok(())
            },
        },
        usage: |_| {
            FETCHES.set(FETCHES.get() + 1);
            if OFFLINE.get() {
                Err(UsageError::Unavailable)
            } else {
                Ok(account())
            }
        },
    }
}

/// A headless window.
struct Window {
    rt: Runtime<State>,
}

impl Window {
    fn open() -> Self {
        let mut rt = Runtime::new(
            State::new(fakes()),
            view::view,
            (WIDTH, HEIGHT),
            Env::new(true, 1.0),
        );
        rt.poll = Some(poll);
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        let mut window = Self { rt };
        window.advance(0.1);
        window
    }

    fn on(page: Page) -> Self {
        let mut window = Self::open();
        window.click(&format!("nav-{page:?}"));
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

    /// Click `key`, scrolling to it first when it is below the fold.
    fn click(&mut self, key: &str) {
        let below = self.rt.elements().iter().any(|element| {
            let [_, y, _, height] = element.rect;
            element.key.as_deref() == Some(key) && y + height > HEIGHT
        });
        if below {
            let key = key.to_string();
            self.rt.update(move |_, tx| tx.scroll_into_view(key));
            self.advance(1.0);
        }
        self.rt.click(key);
        self.advance(0.1);
    }

    /// Click and let the write go through.
    fn change(&mut self, key: &str) {
        self.click(key);
        self.advance(SAVE_DELAY + 0.1);
    }

    fn press(&mut self, key: Key, mods: Mods) {
        let event = KeyEvent { key, mods };
        // The app's capture hook runs ahead of everything while the shortcut
        // card is open; a headless runtime has no way to install it.
        if self.rt.state.capture.is_some() {
            self.rt.update(move |s, tx| {
                capture_key(s, &event, tx);
            });
        } else {
            self.rt.key(event);
        }
        self.advance(0.1);
    }

    fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            self.press(Key::Text(character.to_string()), Mods::default());
        }
    }

    fn command(&mut self, letter: char) {
        let mods = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        self.press(Key::Command(letter), mods);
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
}

#[test]
fn the_sidebar_opens_every_page() {
    let mut window = Window::open();
    assert!(window.shows("row-theme"));
    assert!(window.shows("row-after-copy"));
    for page in Page::ALL {
        window.click(&format!("nav-{page:?}"));
        assert_eq!(window.rt.state.page, page);
        let has_rows = !pages::sections(page, &disk(), Desktop::default()).is_empty();
        let drawn_from_rows = !matches!(page, Page::Usage | Page::Studio | Page::About);
        assert_eq!(has_rows, drawn_from_rows, "{page:?}");
    }
    assert!(window.shows("check-updates"));
}

#[test]
fn a_change_is_written_after_a_pause_and_says_so() {
    let mut window = Window::on(Page::Annotate);
    let before = disk().annotate_inverse_arrow;
    window.click("inverse-arrow");
    assert_eq!(window.rt.state.config.annotate_inverse_arrow, !before);
    assert_eq!(disk().annotate_inverse_arrow, before, "not written yet");

    window.advance(SAVE_DELAY);
    assert_eq!(disk().annotate_inverse_arrow, !before);
    assert!(window.shows("toast"));
    window.advance(NOTICE_SECONDS + 0.2);
    assert!(!window.shows("toast"));
}

#[test]
fn quick_changes_are_written_once() {
    let mut window = Window::on(Page::Annotate);
    for key in ["inverse-arrow", "smooth-drawing", "object-shadow"] {
        window.click(key);
    }
    window.advance(SAVE_DELAY + 0.1);
    assert_eq!(SAVES.get(), 1);
}

#[test]
fn saving_keeps_what_changed_elsewhere() {
    let mut window = Window::on(Page::Annotate);
    DISK.with_borrow_mut(|config| config.cloud_user_email = "tester@example.com".into());
    window.change("inverse-arrow");
    assert_eq!(disk().cloud_user_email, "tester@example.com");
}

#[test]
fn only_the_settings_that_need_it_reach_the_system() {
    let mut window = Window::open();
    window.change("start-at-login");
    assert_eq!(EFFECTS.get(), (false, true, false));
    window.change("tray-icon");
    assert_eq!(EFFECTS.get(), (false, false, true));
}

#[test]
fn the_overlay_and_the_annotate_tool_replace_each_other() {
    let mut window = Window::open();
    DISK.with_borrow_mut(|config| {
        config.after_capture_show_quick_access = true;
        config.after_capture_open_annotate = false;
    });
    window.advance(RELOAD_SECONDS);
    window.change("after-annotate-screenshot");
    assert!(disk().after_capture_open_annotate);
    assert!(!disk().after_capture_show_quick_access);
    window.change("after-quick-access-screenshot");
    assert!(disk().after_capture_show_quick_access);
    assert!(!disk().after_capture_open_annotate);
}

#[test]
fn a_dropdown_picks_a_value_and_closes() {
    let mut window = Window::open();
    window.click("shutter-sound");
    assert!(window.shows("menu"));
    window.change("menu-Pop");
    assert_eq!(disk().shutter_sound, "Pop");
    assert!(!window.shows("menu"));
}

#[test]
fn a_desktop_that_owns_the_sound_locks_it() {
    CUSTOM_SOUND.set(false);
    let mut window = Window::open();
    assert!(window.shows("locked-note"), "the reason is on the page");
    let sounds = disk().play_sounds;
    window.change("play-sounds");
    window.click("shutter-sound");
    assert_eq!(disk().play_sounds, sounds);
    assert!(!window.shows("menu"));
}

#[test]
fn theme_cards_change_the_theme_at_once() {
    let mut window = Window::open();
    window.change("theme-light");
    assert_eq!(disk().ui_theme, "light");
    assert_eq!(window.rt.state.forced_dark(), Some(false));
}

#[test]
fn segments_and_sliders_write_their_values() {
    let mut window = Window::on(Page::QuickAccess);
    window.change("overlay-position-Right");
    assert_eq!(disk().quick_access_position, "Right");
    // A press at the middle of the track is the middle of the range.
    window.change("overlay-size");
    assert!((disk().quick_access_overlay_size - 1.0).abs() < 1e-9);
}

#[test]
fn auto_close_options_wait_for_auto_close() {
    DISK.with_borrow_mut(|config| {
        config.quick_access_auto_close_enabled = false;
        config.quick_access_auto_close_action = "Close".into();
    });
    let mut window = Window::on(Page::QuickAccess);
    window.change("auto-close-action-Hide");
    assert_eq!(disk().quick_access_auto_close_action, "Close");
    window.change("auto-close");
    window.change("auto-close-action-Hide");
    assert_eq!(disk().quick_access_auto_close_action, "Hide");
}

#[test]
fn typed_text_is_saved() {
    DISK.with_borrow_mut(|config| config.rec_filename_pattern = "Clip".into());
    let mut window = Window::on(Page::Recording);
    window.click("filename-pattern-input");
    window.command('a');
    window.type_text("Take {Date}");
    window.advance(SAVE_DELAY + 0.1);
    assert_eq!(disk().rec_filename_pattern, "Take {Date}");
}

#[test]
fn a_failed_save_keeps_the_window_open_until_retried() {
    let mut window = Window::on(Page::Annotate);
    let before = disk().annotate_inverse_arrow;
    FAIL_SAVE.set(true);
    window.change("inverse-arrow");
    assert!(window.shows("save-error"));
    window.click("window-close");
    assert_eq!(window.rt.take_shell_request(), None, "nothing is lost");

    FAIL_SAVE.set(false);
    window.click("retry-save");
    assert!(!window.shows("save-error"));
    assert_eq!(disk().annotate_inverse_arrow, !before);
    window.click("window-close");
    assert_eq!(window.rt.take_shell_request(), Some(Shell::Close));
}

#[test]
fn closing_writes_what_is_still_pending() {
    let mut window = Window::on(Page::Annotate);
    let before = disk().annotate_inverse_arrow;
    window.click("inverse-arrow");
    window.click("window-close");
    assert_eq!(disk().annotate_inverse_arrow, !before);
    assert_eq!(window.rt.take_shell_request(), Some(Shell::Close));
}

#[test]
fn changes_made_elsewhere_show_up() {
    let mut window = Window::on(Page::Recording);
    DISK.with_borrow_mut(|config| config.rec_filename_pattern = "Elsewhere".into());
    window.advance(RELOAD_SECONDS + 0.2);
    assert!(window.reads("Elsewhere"));
}

#[test]
fn quick_capture_runs_after_the_window_is_out_of_the_way() {
    let mut window = Window::open();
    window.click("quick-capture");
    assert_eq!(CAPTURES.get(), 0);
    window.advance(CAPTURE_DELAY + 0.1);
    assert_eq!(CAPTURES.get(), 1);
    assert!(!window.shows("toast"));

    CAPTURE_EXIT.set(1);
    window.click("quick-capture");
    window.advance(CAPTURE_DELAY + 0.1);
    assert!(window.shows("toast"), "a failed capture is reported");
}

fn keys(letter: char) -> (Key, Mods) {
    let mods = Mods {
        cmd: true,
        ctrl: true,
        alt: true,
        ..Mods::default()
    };
    (Key::Command(letter), mods)
}

#[test]
fn a_recorded_shortcut_is_saved_and_syncs_the_hotkeys() {
    let mut window = Window::on(Page::Shortcuts);
    window.click("shortcut-capture-area");
    assert!(window.shows("shortcut-card"));
    assert_eq!(SUPPRESSED.with_borrow(Clone::clone), [true]);

    let (key, mods) = keys('r');
    window.press(key, mods);
    assert!(window.reads("R"));
    window.change("shortcut-set");
    assert!(!window.shows("shortcut-card"));
    assert_eq!(disk().shortcut_capture_area, "Ctrl+Alt+R");
    assert!(EFFECTS.get().0, "hotkeys synced");
    assert_eq!(SUPPRESSED.with_borrow(Clone::clone), [true, false]);
    assert!(window.reads("Capture Area · Ctrl+Alt+R"));
}

#[test]
fn escape_keeps_a_shortcut_and_backspace_removes_it() {
    DISK.with_borrow_mut(|config| config.shortcut_capture_area = "Ctrl+Alt+S".into());
    let mut window = Window::on(Page::Shortcuts);
    window.click("shortcut-capture-area");
    let (key, mods) = keys('k');
    window.press(key, mods);
    window.press(Key::Escape, Mods::default());
    window.advance(SAVE_DELAY + 0.1);
    assert!(!window.shows("shortcut-card"));
    assert!(
        window.rt.state.search.is_none(),
        "the keys stayed in the card"
    );
    assert_eq!(disk().shortcut_capture_area, "Ctrl+Alt+S");

    window.click("shortcut-capture-area");
    window.press(Key::Backspace, Mods::default());
    assert!(window.reads("Shortcut will be disabled"));
    window.change("shortcut-set");
    assert_eq!(disk().shortcut_capture_area, "");
    assert_eq!(
        SUPPRESSED.with_borrow(Clone::clone),
        [true, false, true, false]
    );
}

#[test]
fn leaving_the_page_or_the_window_resumes_the_hotkeys() {
    let mut window = Window::on(Page::Shortcuts);
    window.click("shortcut-capture-area");
    window.rt.update(|s, tx| {
        assert!(close_request(s, tx) == CloseResponse::Close);
    });
    assert_eq!(SUPPRESSED.with_borrow(Clone::clone), [true, false]);
}

#[test]
fn shifted_keys_are_named_for_the_key_itself() {
    use super::shortcuts_page::key_name;
    assert_eq!(
        key_name(&Key::Command('$'), Some('4')).as_deref(),
        Some("4")
    );
    assert_eq!(
        key_name(&Key::Text(",".into()), None).as_deref(),
        Some("comma")
    );
    assert_eq!(key_name(&Key::PrintScreen, None).as_deref(), Some("Print"));
    assert_eq!(key_name(&Key::CapsLock, None), None);
}

#[test]
fn connecting_shows_a_code_and_then_the_account() {
    let mut window = Window::on(Page::Cloud);
    assert!(window.reads("Not connected"));
    window.click("cloud-connect");
    window.advance(0.2);
    assert!(window.shows("signin-code"));
    assert_eq!(
        OPENED.with_borrow(Clone::clone),
        ["https://example.com/device"]
    );
    window.click("signin-copy");
    assert_eq!(COPIED.with_borrow(Clone::clone), ["ABCD-EFGH"]);

    window.advance(3.0);
    assert!(!window.shows("signin-card"));
    assert!(window.reads("Connected"));
    assert!(window.reads("someone@example.com"));
    window.click("view-uploads");
    assert_eq!(UPLOADS.get(), 1);

    window.click("cloud-logout");
    assert!(window.reads("Not connected"));
    assert!(!window.shows("view-uploads"));
}

#[test]
fn a_sign_in_that_fails_or_expires_offers_another_code() {
    OFFLINE.set(true);
    let mut window = Window::on(Page::Cloud);
    window.click("cloud-connect");
    window.advance(0.2);
    assert!(window.shows("signin-retry"));

    OFFLINE.set(false);
    POLLS.set(u32::MAX / 2);
    window.click("signin-retry");
    window.advance(0.2);
    assert!(window.shows("signin-code"));
    window.click("signin-close");
    let polled = POLLS.get();
    window.advance(3.0);
    assert!(!window.shows("signin-card"));
    assert_eq!(POLLS.get(), polled, "a closed card stops asking");
}

#[test]
fn the_connect_link_opens_the_sign_in_card() {
    let mut window = Window::open();
    window
        .rt
        .update(|s, tx| open_link(s, "apexshot://cloud/connect", tx));
    window.advance(0.3);
    assert_eq!(window.rt.state.page, Page::Cloud);
    assert!(window.shows("signin-card"));
}

#[test]
fn xbackbone_settings_are_saved_and_tested_as_typed() {
    let mut window = Window::on(Page::Cloud);
    window.click("xbackbone-test");
    assert!(window.reads("Enter your instance URL first."));
    window.click("xbackbone-url-input");
    window.type_text("https://files.test");
    window.click("xbackbone-token-input");
    window.type_text("secret-token");
    assert!(!window.reads("secret-token"), "the token stays hidden");
    window.click("xbackbone-test");
    assert!(window.reads("Connected — token is valid."));
    window.advance(SAVE_DELAY + 0.1);
    assert_eq!(disk().xbackbone_url, "https://files.test");
    assert_eq!(disk().xbackbone_api_token, "secret-token");
}

#[test]
fn an_unchosen_folder_shows_where_files_go_without_writing_it() {
    let folder = Field::ScreenshotFolder.fallback();
    assert!(!folder.is_empty());
    let mut window = Window::on(Page::Screenshots);
    assert_eq!(window.rt.state.field(Field::ScreenshotFolder).text, folder);
    window.change("show-pointer");
    window.advance(RELOAD_SECONDS);
    assert_eq!(disk().screenshot_export_location, "");
    assert_eq!(window.rt.state.field(Field::ScreenshotFolder).text, folder);
}

#[test]
fn search_finds_a_setting_and_marks_it() {
    let mut window = Window::open();
    window.command('k');
    assert!(window.shows("search-panel"));
    window.type_text("pointer");
    assert!(window.reads("Include pointer when available"));
    window.press(Key::Enter, Mods::default());
    assert_eq!(window.rt.state.page, Page::Screenshots);
    assert!(!window.shows("search-panel"));
    assert_eq!(
        window.rt.state.highlight.map(|(row, _)| row),
        Some("show-pointer")
    );
    window.advance(HIGHLIGHT_SECONDS + 0.1);
    assert!(window.rt.state.highlight.is_none());
}

#[test]
fn search_moves_with_the_arrows_and_closes_on_escape() {
    let mut window = Window::open();
    window.click("search-open");
    window.press(Key::Down, Mods::default());
    window.press(Key::Down, Mods::default());
    window.press(Key::Enter, Mods::default());
    assert_eq!(window.rt.state.page, Page::QuickAccess);

    window.command('k');
    window.press(Key::Escape, Mods::default());
    assert!(!window.shows("search-panel"));
}

#[test]
fn search_ranks_pages_then_titles_then_mentions() {
    let config = start_config();
    let desktop = Desktop {
        custom_shutter_sound: true,
        portal_only: false,
    };
    let hits = search::results("record", &config, desktop);
    assert_eq!((hits[0].page, hits[0].row), (Page::Recording, None));
    assert!(hits.iter().skip(1).all(|hit| hit.row.is_some()));
    // A choice inside a setting finds the setting.
    let hits = search::results("webp", &config, desktop);
    assert_eq!(hits[0].row, Some("screenshot-format"));
    assert!(search::results("zzzz", &config, desktop).is_empty());
    assert_eq!(
        search::results("", &config, desktop).len(),
        Page::ALL.len().min(11)
    );
}

#[test]
fn every_row_has_its_own_name() {
    let config = start_config();
    let desktop = Desktop::default();
    let mut seen = std::collections::HashSet::new();
    for page in Page::ALL {
        for section in pages::sections(page, &config, desktop) {
            for row in section.rows {
                assert!(seen.insert(row.id), "{} is used twice", row.id);
            }
        }
    }
}

#[test]
fn about_links_go_where_the_classic_window_sends_them() {
    let mut window = Window::on(Page::About);
    window.click("check-updates");
    window.click("ko-fi");
    assert_eq!(
        OPENED.with_borrow(Clone::clone),
        [
            crate::settings::about::RELEASES_URL,
            crate::settings::about::KOFI_URL
        ]
    );
}

#[test]
fn usage_asks_a_signed_out_reader_to_connect() {
    let window = Window::on(Page::Usage);
    assert!(window.shows("usage-signed-out"));
    assert!(!window.shows("usage-refresh"));
    assert_eq!(FETCHES.get(), 0, "nothing to ask without an account");
}

#[test]
fn usage_shows_the_account_and_opens_billing() {
    DISK.set(signed_in());
    let mut window = Window::on(Page::Usage);
    assert!(window.reads("someone@example.com"));
    assert!(window.reads("1.5 GiB of 25 GiB"));
    assert!(window.reads("42 · Unlimited"));
    assert!(window.reads("90 days"));
    assert_eq!(FETCHES.get(), 1);

    window.click("usage-refresh");
    assert_eq!(FETCHES.get(), 2);
    window.click("manage-billing");
    assert_eq!(
        OPENED.with_borrow(Clone::clone),
        [crate::settings::usage::BILLING_URL]
    );
}

#[test]
fn usage_offers_a_retry_and_keeps_readings_through_a_failed_refresh() {
    DISK.set(signed_in());
    OFFLINE.set(true);
    let mut window = Window::on(Page::Usage);
    assert!(window.shows("usage-failed"));

    OFFLINE.set(false);
    window.click("usage-retry");
    assert!(window.shows("usage-data"));

    OFFLINE.set(true);
    window.click("usage-refresh");
    assert!(window.shows("usage-data"));
    assert!(window.reads("Could not refresh. Showing previous values."));
}

#[test]
fn usage_follows_a_sign_out_made_elsewhere() {
    DISK.set(signed_in());
    let mut window = Window::on(Page::Usage);
    DISK.set(start_config());
    window.advance(RELOAD_SECONDS + 0.2);
    assert!(window.shows("usage-signed-out"));
}

#[test]
fn studio_shows_the_license_and_copies_it() {
    let mut window = Window::on(Page::Studio);
    assert!(window.reads("Active"));
    assert!(window.reads("device-1234"));
    assert!(window.reads("Invoice from Northwind"));

    window.click("copy-device-id");
    assert!(window.reads("Copied"));
    window.click("copy-license");
    assert_eq!(COPIED.with_borrow(Clone::clone), ["device-1234", "the-key"]);
    window.advance(2.5);
    assert!(!window.reads("Copied"));
}

#[test]
fn studio_activates_a_license_and_reports_a_bad_one() {
    FACTS.set(unlicensed());
    let mut window = Window::on(Page::Studio);
    assert!(window.reads("Free"));
    window.click("license-input");
    window.type_text("nope");
    window.click("activate-license");
    assert!(window.reads("That key is not valid."));

    window.rt.state.studio.token_for_test("good-key");
    window.click("activate-license");
    assert!(window.reads("Active"));
    assert!(window.shows("replace-license"));
}

#[test]
fn studio_downloads_the_model_then_turns_names_on_and_tests_it() {
    FACTS.set(unlicensed());
    let mut window = Window::on(Page::Studio);
    window.click("model-download");
    window.advance(SAVE_DELAY + 0.1);
    assert!(disk().organizer_ai_enabled);
    assert!(window.shows("model-test"));
    assert!(window.rt.elements().iter().any(|element| {
        element
            .text
            .as_deref()
            .is_some_and(|text| text.contains("Named a sample in 0.9 s"))
    }));

    window.click("model-remove");
    window.advance(SAVE_DELAY + 0.1);
    assert!(!disk().organizer_ai_enabled);
    assert!(window.shows("model-download"));
}

/// Nothing spills past the window at its smallest size.
#[test]
fn every_page_fits_the_smallest_window_width() {
    let mut rt = Runtime::new(
        State::new(fakes()),
        view::view,
        (MIN_WIDTH, MIN_HEIGHT),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    for page in Page::ALL {
        rt.update(|s, _| s.go(page));
        rt.frame(0.5);
        for element in rt.elements() {
            let [x, _, width, _] = element.rect;
            assert!(
                element.exiting || x + width <= MIN_WIDTH + 0.5,
                "{page:?}: {:?} ends at {}",
                element.key,
                x + width
            );
        }
    }
}

/// Renders the pages to PNGs for review:
/// `APEXSHOT_SETTINGS_SNAPSHOTS=<dir> cargo test --features rune-settings
/// --lib snapshot_every_page -- --ignored`
#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_every_page() {
    use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};

    let Ok(directory) = std::env::var("APEXSHOT_SETTINGS_SNAPSHOTS") else {
        return;
    };
    let shoot = |name: &str, theme: &str, language: &str, prepare: fn(&mut State, &mut Tx)| {
        DISK.set(AppConfig {
            ui_theme: theme.into(),
            ui_language: language.into(),
            screenshot_export_location: "/home/user/Pictures/ApexShot".into(),
            video_export_location: "/home/user/Videos/ApexShot".into(),
            ..signed_in()
        });
        let app = App::new(spec()).with_state(State::new(fakes()));
        let config = HeadlessStepperConfig {
            size: Some((WIDTH, HEIGHT)),
            dark: theme != "light",
            ..Default::default()
        };
        let mut stepper = HeadlessStepper::new(app, config).expect("a headless window");
        stepper.step_frame().expect("the first frame");
        stepper.update(prepare);
        for _ in 0..90 {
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
    for theme in ["dark", "light"] {
        for (name, prepare) in [
            (
                "general",
                (|s, _| s.go(Page::General)) as fn(&mut State, &mut Tx),
            ),
            ("quick-access", |s, _| s.go(Page::QuickAccess)),
            ("recording", |s, _| s.go(Page::Recording)),
            ("screenshots", |s, _| s.go(Page::Screenshots)),
            ("annotate", |s, _| s.go(Page::Annotate)),
            ("advanced", |s, _| s.go(Page::Advanced)),
            ("about", |s, _| s.go(Page::About)),
            ("usage", |s, _| s.go(Page::Usage)),
            ("studio", |s, _| s.go(Page::Studio)),
            ("shortcuts", |s, _| s.go(Page::Shortcuts)),
            ("shortcut-card", |s, _| {
                s.go(Page::Shortcuts);
                s.record_shortcut("shortcut-capture-area", "Capture Area".into(), |_, _| {});
            }),
            ("cloud", |s, _| s.go(Page::Cloud)),
            ("sign-in", |s, _| {
                s.go(Page::Cloud);
                s.start_sign_in();
            }),
            ("saved", |s, tx| {
                s.go(Page::General);
                s.edit(("play-sounds", ""), tx, |c| c.play_sounds = false);
                s.save();
            }),
            ("after-capture", |s, tx| {
                s.reveal(Page::General, Some("after-copy"), tx)
            }),
            ("search", |s, tx| {
                s.open_search(tx);
                if let Some(search) = &mut s.search {
                    search.query = TextEdit::new("record");
                }
            }),
            ("menu", |s, _| {
                s.go(Page::General);
                s.menu = Some("language");
            }),
        ] {
            shoot(&format!("{theme}-{name}"), theme, "en", prepare);
        }
    }
    CUSTOM_SOUND.set(false);
    shoot("sound-locked", "dark", "en", |s, tx| {
        s.go(Page::General);
        tx.scroll_into_view("row-tray-icon");
    });
    CUSTOM_SOUND.set(true);
    shoot("rtl-recording", "dark", "ar", |s, _| s.go(Page::Recording));
    shoot("rtl-shortcuts", "dark", "ar", |s, _| s.go(Page::Shortcuts));
    shoot("rtl-saved", "dark", "ar", |s, tx| {
        s.go(Page::Cloud);
        s.edit(("cloud-nudge", ""), tx, |c| c.cloud_nudge_enabled = false);
        s.save();
    });
}
