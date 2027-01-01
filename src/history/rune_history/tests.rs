use std::cell::{Cell, RefCell};
use std::time::{Duration, SystemTime};

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::model::{group_title, Action, Item, Section};
use super::*;
use crate::cloud::listing::CloudUpload;
use crate::history::scan::CaptureEntry;

// The fakes run on the test's own thread, so each test sees only its own.
thread_local! {
    static DISK: RefCell<AppConfig> = RefCell::new(start_config());
    /// The files each library holds: (name, hours old).
    static FILES: RefCell<Vec<(String, u64)>> = RefCell::new(start_files());
    static PERFORMED: RefCell<Vec<(Action, String)>> = const { RefCell::new(Vec::new()) };
    static FAIL_ACTIONS: Cell<bool> = const { Cell::new(false) };
    static NEEDS_SIGN_IN: Cell<bool> = const { Cell::new(false) };
    static CONNECTS: Cell<u32> = const { Cell::new(0) };
    static CARD_CONNECTS: Cell<bool> = const { Cell::new(false) };
    static THUMBNAILS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static PAGES: Cell<u32> = const { Cell::new(0) };
    static OFFLINE: Cell<bool> = const { Cell::new(false) };
    static NEWER_RELEASE: Cell<bool> = const { Cell::new(false) };
    /// What the update card and its links did, in order.
    static UPDATE_CALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn noted(call: String) {
    UPDATE_CALLS.with_borrow_mut(|calls| calls.push(call));
}

fn start_config() -> AppConfig {
    AppConfig {
        ui_language: "en".into(),
        ui_theme: "dark".into(),
        ..AppConfig::default()
    }
}

fn signed_in() -> AppConfig {
    AppConfig {
        cloud_api_token: "token".into(),
        cloud_backend_url: "http://127.0.0.1:1".into(),
        ..start_config()
    }
}

fn start_files() -> Vec<(String, u64)> {
    ["alpha", "bravo", "charlie", "delta", "echo"]
        .into_iter()
        .zip([0, 1, 30, 24 * 40, 24 * 41])
        .map(|(name, hours)| (format!("{name}.png"), hours))
        .collect()
}

fn entry(name: &str, hours: u64, kind: MediaKind) -> Item {
    Item::capture(CaptureEntry {
        path: PathBuf::from(format!("/captures/{name}")),
        display_name: name.to_string(),
        modified: Some(SystemTime::now() - Duration::from_secs(hours * 3600)),
        size_bytes: 2048,
        kind,
    })
}

fn upload(id: u32) -> CloudUpload {
    CloudUpload {
        id: format!("up{id}"),
        filename: format!("shot-{id}.png"),
        share_url: Some(format!("https://example.com/{id}")),
        thumbnail_url: Some(format!("https://example.com/{id}.png")),
        size_bytes: Some(1024),
        content_type: Some("image/png".into()),
        created_at: None,
    }
}

fn fakes() -> Services {
    Services {
        scan: |section| {
            let items = match section {
                Section::Screenshots => FILES.with_borrow(|files| {
                    files
                        .iter()
                        .map(|(name, hours)| entry(name, *hours, MediaKind::Image))
                        .collect()
                }),
                Section::Recordings => vec![
                    entry("clip.mp4", 2, MediaKind::Video),
                    entry("loop.gif", 3, MediaKind::Video),
                ],
                _ => Vec::new(),
            };
            Listed { items, index: None }
        },
        page: |pager, _| {
            PAGES.set(PAGES.get() + 1);
            if OFFLINE.get() {
                return (pager, Err("offline".into()));
            }
            let first = PAGES.get() == 1;
            let page = UploadsPage {
                items: vec![upload(PAGES.get())],
                has_more: first,
                next_cursor: None,
            };
            (pager, Ok(Some(page)))
        },
        perform: |action, item| {
            PERFORMED.with_borrow_mut(|done| done.push((action, item.name.clone())));
            if FAIL_ACTIONS.get() {
                Err("it did not work".into())
            } else {
                Ok("done".into())
            }
        },
        thumbnail: |request| {
            let name = match request.source {
                ThumbnailSource::Local(entry) => entry.display_name,
                ThumbnailSource::Remote(url) => url,
            };
            THUMBNAILS.with_borrow_mut(|asked| asked.push(name));
        },
        preview: |_| PreviewData {
            picture: None,
            dimensions: Some((1920, 1080)),
            seconds: None,
        },
        config: || DISK.with_borrow(Clone::clone),
        needs_sign_in: |_| NEEDS_SIGN_IN.get(),
        connect: || {
            CONNECTS.set(CONNECTS.get() + 1);
            Ok(())
        },
        ask_to_upload: || {
            CONNECTS.set(CONNECTS.get() + 1);
            Ok(CARD_CONNECTS.get())
        },
        update: || {
            NEWER_RELEASE.get().then(|| Update {
                version: "9.9.9".into(),
                notes: Some("https://example.com/notes".into()),
                install: |version| noted(format!("install {version}")),
                snooze: |version| noted(format!("snooze {version}")),
            })
        },
        open_url: |url| noted(format!("open {url}")),
        spawn: |job| job(),
    }
}

fn key_of(name: &str) -> String {
    format!("/captures/{name}")
}

/// A headless window.
struct Window {
    rt: Runtime<State>,
}

impl Window {
    fn open() -> Self {
        Self::sized(Section::Screenshots, (WIDTH, HEIGHT))
    }

    fn sized(section: Section, size: (f32, f32)) -> Self {
        let mut rt = Runtime::new(
            State::new(fakes(), section),
            view::view,
            size,
            Env::new(true, 1.0),
        );
        rt.poll = Some(poll);
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt.update(|s, _| s.start());
        let mut window = Self { rt };
        window.advance(0.3);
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

    fn centre(&self, key: &str) -> (f32, f32) {
        let element = self
            .rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element {key}"));
        let [x, y, width, height] = element.rect;
        (x + width / 2.0, y + height / 2.0)
    }

    fn double_click(&mut self, key: &str) {
        let (x, y) = self.centre(key);
        for _ in 0..2 {
            self.rt.pointer_down(x, y);
            self.rt.pointer_up(x, y);
            self.rt.frame(0.03);
        }
        self.advance(0.1);
    }

    fn right_click(&mut self, key: &str) {
        let (x, y) = self.centre(key);
        self.rt.secondary_down(x, y);
        self.rt.secondary_up(x, y);
        self.advance(0.1);
    }

    fn press(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.advance(0.1);
    }

    fn command(&mut self, letter: char) {
        let mods = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        self.press(Key::Command(letter), mods);
    }

    fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            self.press(Key::Text(character.to_string()), Mods::default());
        }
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

    fn selected(&self) -> Option<&str> {
        self.rt.state.selected.as_deref()
    }

    fn performed(&self) -> Vec<(Action, String)> {
        PERFORMED.with_borrow(Clone::clone)
    }
}

#[test]
fn the_sidebar_counts_each_library_and_the_grid_is_grouped_by_date() {
    let mut window = Window::open();
    assert!(window.shows(&key_of("alpha.png")));
    assert!(window.reads("Today"));
    assert!(window.reads("5"), "screenshots are counted");
    assert!(window.reads("2"), "recordings are counted");

    window.click("nav-Recordings");
    assert!(window.shows(&key_of("clip.mp4")));
    window.click("nav-MotionEdits");
    assert!(window.reads("No motion edits yet"));
}

#[test]
fn dates_fall_under_the_right_headings() {
    let now = SystemTime::now();
    let ago = |days: u64| Some(now - Duration::from_secs(days * 24 * 3600));
    assert_eq!(group_title(ago(0), now), "Today");
    assert_eq!(group_title(ago(1), now), "Yesterday");
    assert_eq!(group_title(ago(3), now), "Earlier this week");
    assert_eq!(group_title(None, now), "Date unknown");
    let older = group_title(ago(400), now);
    assert!(older.contains("20"), "a month and a year: {older}");
}

#[test]
fn a_long_name_is_cut_in_the_middle() {
    let name = "ApexShot-2026-12-31_14-10-05.png";
    let short = view::short_name(name, 130.0);
    assert!(short.starts_with("ApexShot"), "{short}");
    assert!(short.ends_with("-05.png"), "{short}");
    assert!(short.contains('\u{2026}') && short.chars().count() < name.len());
    assert_eq!(view::short_name("a.png", 130.0), "a.png");
}

#[test]
fn clicking_shows_the_details_and_the_actions() {
    let mut window = Window::open();
    assert!(window.shows("panel-empty"));
    window.click(&key_of("alpha.png"));
    assert_eq!(window.selected(), Some(key_of("alpha.png").as_str()));
    assert!(window.reads("1920 × 1080 · 2 KB"));
    for action in ["editor", "open", "copy", "reveal", "upload", "delete"] {
        assert!(window.shows(&format!("do-{action}")), "{action}");
    }
    window.click("do-copy");
    assert_eq!(window.performed(), [(Action::Copy, "alpha.png".into())]);
    assert!(window.reads("done"));
}

#[test]
fn a_gif_offers_no_editor() {
    let mut window = Window::open();
    window.click("nav-Recordings");
    window.click(&key_of("loop.gif"));
    assert!(!window.shows("do-editor"));
    window.click(&key_of("clip.mp4"));
    assert!(window.shows("do-editor"));
}

#[test]
fn a_double_click_opens_and_selecting_does_not_move_the_grid() {
    let mut window = Window::open();
    let before = window.centre(&key_of("bravo.png"));
    window.double_click(&key_of("bravo.png"));
    assert_eq!(window.centre(&key_of("bravo.png")), before);
    assert_eq!(window.performed(), [(Action::Open, "bravo.png".into())]);
}

#[test]
fn a_right_click_opens_the_menu_and_escape_closes_it() {
    let mut window = Window::open();
    window.right_click(&key_of("alpha.png"));
    assert!(window.shows("menu"));
    window.click("menu-reveal");
    assert!(!window.shows("menu"));
    assert_eq!(window.performed(), [(Action::Reveal, "alpha.png".into())]);

    window.right_click(&key_of("bravo.png"));
    window.press(Key::Escape, Mods::default());
    assert!(!window.shows("menu"));
    assert_eq!(window.selected(), Some(key_of("bravo.png").as_str()));
}

#[test]
fn deleting_asks_first_and_moves_on_to_the_neighbour() {
    let mut window = Window::open();
    window.click(&key_of("bravo.png"));
    window.click("do-delete");
    assert!(window.shows("confirm-card"));
    window.click("confirm-cancel");
    assert!(window.performed().is_empty());

    window.click("do-delete");
    window.click("confirm-delete");
    assert_eq!(window.performed(), [(Action::Delete, "bravo.png".into())]);
    assert!(!window.shows(&key_of("bravo.png")));
    assert_eq!(window.selected(), Some(key_of("charlie.png").as_str()));
}

#[test]
fn a_failed_action_says_so_and_keeps_the_item() {
    FAIL_ACTIONS.set(true);
    let mut window = Window::open();
    window.click(&key_of("alpha.png"));
    window.click("do-delete");
    window.click("confirm-delete");
    assert!(window.reads("it did not work"));
    assert!(window.shows(&key_of("alpha.png")));
}

#[test]
fn the_keyboard_moves_opens_and_deletes() {
    let mut window = Window::open();
    window.press(Key::Right, Mods::default());
    assert_eq!(window.selected(), Some(key_of("alpha.png").as_str()));
    window.press(Key::Right, Mods::default());
    assert_eq!(window.selected(), Some(key_of("bravo.png").as_str()));
    window.press(Key::Left, Mods::default());
    window.press(Key::Enter, Mods::default());
    window.command('c');
    assert_eq!(
        window.performed(),
        [
            (Action::Open, "alpha.png".into()),
            (Action::Copy, "alpha.png".into()),
        ]
    );
    window.press(Key::Delete, Mods::default());
    assert!(window.shows("confirm-card"));
    window.press(Key::Escape, Mods::default());
    assert!(!window.shows("confirm-card"));
    window.press(Key::Escape, Mods::default());
    assert_eq!(window.selected(), None);
}

#[test]
fn search_narrows_the_grid_and_escape_clears_it() {
    let mut window = Window::open();
    window.command('f');
    window.type_text("char");
    assert!(window.shows(&key_of("charlie.png")));
    assert!(!window.shows(&key_of("alpha.png")));

    window.type_text("zzz");
    assert!(window.shows("no-matches"));
    window.press(Key::Escape, Mods::default());
    window.press(Key::Escape, Mods::default());
    assert!(window.shows(&key_of("alpha.png")));
}

#[test]
fn the_search_field_keeps_its_own_keys() {
    let mut window = Window::open();
    window.click(&key_of("alpha.png"));
    window.click("search-input");
    window.type_text("cha");
    assert!(!window.shows(&key_of("alpha.png")));
    assert_eq!(window.selected(), None, "a hidden capture is let go");

    // Delete and Ctrl+C belong to the text while typing.
    window.press(Key::Delete, Mods::default());
    window.command('c');
    assert!(!window.shows("confirm-card"));
    assert!(window.performed().is_empty());

    // Return goes to the first result, and the grid has the keys again.
    window.press(Key::Enter, Mods::default());
    assert_eq!(window.selected(), Some(key_of("charlie.png").as_str()));
    window.command('c');
    assert_eq!(window.performed(), [(Action::Copy, "charlie.png".into())]);

    window.click("search-input");
    window.press(Key::Escape, Mods::default());
    assert!(window.shows(&key_of("alpha.png")), "one Escape clears it");
}

#[test]
fn search_finds_a_screenshot_by_the_text_on_it() {
    let path = std::env::temp_dir().join(format!(
        "apexshot-history-index-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &path,
        r#"{"version":1,"entries":[{"path":"/captures/delta.png","original_name":"delta.png",
            "app":"Firefox","site":null,"window_title":null,
            "captured_at":"2026-12-30T10:00:00+00:00","text":"Northwind invoice total",
            "auto_named":false}]}"#,
    )
    .unwrap();
    let mut window = Window::open();
    window.rt.state.index = Some(apexshot_organizer::index::Index::load(&path).unwrap());
    let _ = std::fs::remove_file(&path);

    for query in ["northwind", "invoice total", "app:firefox"] {
        window.click("search-input");
        window.command('a');
        window.type_text(query);
        assert!(window.shows(&key_of("delta.png")), "{query}");
        assert!(!window.shows(&key_of("alpha.png")), "{query}");
    }

    // Recordings have no text index; only their names are searched.
    window.click("nav-Recordings");
    window.click("search-input");
    window.type_text("loop");
    assert!(window.shows(&key_of("loop.gif")));
    assert!(!window.shows(&key_of("clip.mp4")));
}

#[test]
fn the_search_is_centred_over_the_grid_at_both_sizes() {
    for width in [WIDTH, MIN_WIDTH] {
        let window = Window::sized(Section::Screenshots, (width, HEIGHT));
        let (x, _) = window.centre("search");
        let grid_centre = 232.0 + (width - 232.0 - 280.0) / 2.0;
        assert!(
            (x - grid_centre).abs() < 1.0,
            "{width}: {x} vs {grid_centre}"
        );
    }
}

#[test]
fn thumbnails_are_asked_for_only_as_cards_come_on_screen() {
    FILES.set((0..600).map(|i| (format!("{i:03}.png"), i)).collect());
    let window = Window::open();
    let asked = THUMBNAILS.with_borrow(Vec::len);
    assert!(asked > 0, "visible cards ask");
    assert!(asked < 60, "not the whole library: {asked}");
    assert!(!window.shows(&key_of("599.png")));
}

#[test]
fn the_cloud_asks_a_signed_out_reader_to_sign_in() {
    let mut window = Window::open();
    window.click("nav-Cloud");
    assert!(window.shows("cloud-signed-out"));
    window.click("cloud-sign-in");
    assert_eq!(CONNECTS.get(), 1);

    // Signing in elsewhere fills the page.
    DISK.set(signed_in());
    window.advance(RELOAD_SECONDS + 0.2);
    assert!(window.shows("cloud:up1"));
}

#[test]
fn the_cloud_loads_more_and_opens_links() {
    DISK.set(signed_in());
    let mut window = Window::open();
    window.click("nav-Cloud");
    assert!(window.reads("1+"), "more pages are on the server");
    window.click("load-more");
    assert!(window.shows("cloud:up2"));
    assert!(!window.shows("load-more"));

    window.click("cloud:up1");
    assert!(window.shows("do-browser"));
    assert!(window.reads("Copy link"));
    assert!(!window.shows("action-bar"));
    window.double_click("cloud:up1");
    window.click("do-copy-link");
    assert_eq!(
        window.performed(),
        [
            (Action::Browser, "shot-1.png".into()),
            (Action::CopyLink, "shot-1.png".into()),
        ]
    );
}

#[test]
fn a_cloud_failure_offers_a_retry_and_xbackbone_says_why_it_is_empty() {
    DISK.set(signed_in());
    OFFLINE.set(true);
    let mut window = Window::open();
    window.click("nav-Cloud");
    assert!(window.shows("cloud-failed"));
    OFFLINE.set(false);
    window.click("cloud-retry");
    assert!(window.shows("grid"));

    DISK.set(AppConfig {
        cloud_destination: "xbackbone".into(),
        ..signed_in()
    });
    window.advance(RELOAD_SECONDS + 0.2);
    assert!(window.shows("cloud-elsewhere"));
}

#[test]
fn history_can_open_on_the_cloud_page() {
    DISK.set(signed_in());
    let window = Window::sized(Section::Cloud, (WIDTH, HEIGHT));
    assert!(window.shows("cloud:up1"));
}

#[test]
fn a_newer_release_is_offered_until_it_is_taken_or_put_off() {
    NEWER_RELEASE.set(true);
    let mut window = Window::open();
    assert!(window.shows("update"));
    window.click("update-notes");
    window.click("update-install");
    assert!(!window.shows("update"));

    let mut window = Window::open();
    window.click("update-close");
    assert!(!window.shows("update"));
    assert_eq!(
        UPDATE_CALLS.with_borrow(Clone::clone),
        [
            "open https://example.com/notes",
            "snooze 9.9.9",
            "install 9.9.9",
            "snooze 9.9.9",
        ]
    );
}

#[test]
fn an_upload_follows_only_a_sign_in_card_that_connected() {
    NEEDS_SIGN_IN.set(true);
    let mut window = Window::open();
    window.click(&key_of("alpha.png"));

    // Dismissed: nothing is uploaded, not even after a later sign-in.
    window.click("do-upload");
    assert_eq!(CONNECTS.get(), 1);
    NEEDS_SIGN_IN.set(false);
    DISK.set(signed_in());
    window.advance(RELOAD_SECONDS + 0.2);
    assert!(window.performed().is_empty());

    NEEDS_SIGN_IN.set(true);
    CARD_CONNECTS.set(true);
    window.click("do-upload");
    window.advance(0.1);
    assert_eq!(window.performed(), [(Action::Upload, "alpha.png".into())]);
}

#[test]
fn every_library_fits_the_smallest_window() {
    DISK.set(signed_in());
    let mut window = Window::sized(Section::Screenshots, (MIN_WIDTH, MIN_HEIGHT));
    for section in Section::ALL {
        window.click(&format!("nav-{section:?}"));
        for element in window.rt.elements() {
            let [x, _, width, _] = element.rect;
            assert!(
                element.exiting || x + width <= MIN_WIDTH + 0.5,
                "{section:?}: {:?} ends at {}",
                element.key,
                x + width
            );
        }
    }
}

/// A stand-in picture, so the renders have something to show.
fn gradient(seed: u32, width: u32, height: u32) -> Pixels {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let hue = seed.wrapping_mul(47) % 200;
            let bar = y < height / 9;
            let (r, g, b) = if bar {
                (44, 44, 50)
            } else {
                (
                    (40 + hue + x * 80 / width) % 256,
                    (60 + y * 120 / height) % 256,
                    (220 - hue / 2) % 256,
                )
            };
            rgba.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
        }
    }
    Pixels::from_rgba(width, height, rgba)
}

/// Renders the window to PNGs for review:
/// `APEXSHOT_HISTORY_SNAPSHOTS=<dir> cargo test --features rune-history
/// --lib snapshot_history -- --ignored`
#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_history() {
    use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};

    let Ok(directory) = std::env::var("APEXSHOT_HISTORY_SNAPSHOTS") else {
        return;
    };
    FILES.set(
        (0..14u64)
            .map(|i| {
                let hours = [0, 1, 3, 5, 26, 28, 75, 80, 100, 900, 901, 950, 1700, 1800];
                (
                    format!("apexshot_2026-12-{:02}_14-{:02}.png", 31 - i, 10 + i),
                    hours[i as usize],
                )
            })
            .collect(),
    );
    let shoot = |name: &str, config: AppConfig, prepare: fn(&mut State, &mut Tx)| {
        DISK.set(config.clone());
        PAGES.set(0);
        let mut state = State::new(fakes(), Section::Screenshots);
        state.start();
        while let Ok(message) = state.inbox.try_recv() {
            if let Message::Listed(section, listed) = message {
                let library = &mut state.libraries[section as usize];
                library.items = listed.items;
                library.loaded = true;
                library.loading = false;
            }
        }
        state.relayout();
        for (seed, item) in state.libraries[0].items.iter().enumerate() {
            let picture = gradient(seed as u32, 260, 150);
            state.thumbs.insert(item.key.clone(), Thumb::Ready(picture));
        }
        let app = App::new(spec()).with_state(state);
        let headless = HeadlessStepperConfig {
            size: Some((WIDTH, HEIGHT)),
            dark: config.ui_theme != "light",
            ..Default::default()
        };
        let mut stepper = HeadlessStepper::new(app, headless).expect("a headless window");
        stepper.step_frame().expect("the first frame");
        stepper.update(prepare);
        for _ in 0..60 {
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
    let select_second: fn(&mut State, &mut Tx) = |s, _| {
        let key = s.shown_item(1).map(|item| item.key.clone()).unwrap();
        s.select(key);
        s.preview = Some(Preview {
            key: s.selected.clone().unwrap(),
            picture: Some(gradient(1, 560, 320)),
            dimensions: Some((1920, 1080)),
            seconds: None,
        });
    };
    let light = || AppConfig {
        ui_theme: "light".into(),
        ..start_config()
    };
    shoot("1-grid", start_config(), |_, _| {});
    shoot("2-selected", start_config(), select_second);
    shoot("3-menu", start_config(), |s, _| {
        let key = s.shown_item(5).map(|item| item.key.clone()).unwrap();
        s.open_menu(key, 620.0, 330.0);
    });
    shoot("4-delete", start_config(), |s, _| {
        let key = s.shown_item(1).map(|item| item.key.clone()).unwrap();
        s.select(key.clone());
        s.confirm = Some(key);
    });
    shoot("5-empty", start_config(), |s, _| {
        s.open_section(Section::VideoEdits)
    });
    shoot("6-cloud-signed-out", start_config(), |s, _| {
        s.open_section(Section::Cloud)
    });
    shoot("7-light", light(), select_second);
    shoot("9-notice", start_config(), |s, tx| {
        s.show_toast("Deleted shot-01.png".into(), false, tx);
    });
    shoot(
        "8-rtl",
        AppConfig {
            ui_language: "ar".into(),
            ..start_config()
        },
        select_second,
    );
}
