//! The Rune Settings window.
//!
//! Built with the `rune-settings` feature, which is on by default;
//! `APEXSHOT_SETTINGS_BACKEND=gtk` opens the GTK window instead.
//!
//! Saving keeps the GTK window's rules: a change is written after a short
//! pause, on top of the file as it is then, and hotkeys, login startup and the
//! daemon follow through the same code.
//!
//! The Windows build compiles this same window. Whatever differs between the
//! two is in each build's `rune_platform`.

// The Windows crate includes this file by path, so each child is named too.
#[path = "rune_settings/about_page.rs"]
mod about_page;
#[path = "rune_settings/cloud_page.rs"]
mod cloud_page;
#[path = "rune_settings/controls.rs"]
mod controls;
#[path = "rune_settings/pages.rs"]
mod pages;
#[path = "rune_settings/search.rs"]
mod search;
#[path = "rune_settings/shortcuts_page.rs"]
mod shortcuts_page;
#[path = "rune_settings/studio_page.rs"]
mod studio_page;
#[cfg(test)]
#[path = "rune_settings/tests.rs"]
mod tests;
#[path = "rune_settings/usage_page.rs"]
mod usage_page;
#[path = "rune_settings/view.rs"]
mod view;

use std::sync::mpsc;

use rune::{
    App, AppSpec, CloseResponse, FileDialogOptions, Key, KeyEvent, Mods, TextEdit, Titlebar, Tx,
    Waker,
};

pub(super) use self::pages::Desktop;
pub(super) use self::shortcuts_page::ShortcutHealth;
use super::actions::{self, SaveState};
use super::rune_platform as platform;
use super::usage_model::{session_key, Readings, RequestState};
use super::InitialPage;
use crate::app_links::{classify_link, AppLink};
use crate::capture::SaveConfig;
use crate::cloud::usage::{UsageError, UsageSnapshot};
use crate::config::{is_cloud_logged_in, AppConfig};
use crate::hotkeys::conflicts::Combo;
use crate::i18n::{t, tfmt};
use crate::rune_ui::{Glyph, Update};

const BACKEND_ENV: &str = "APEXSHOT_SETTINGS_BACKEND";

const WIDTH: f32 = 980.0;
const HEIGHT: f32 = 680.0;
const MIN_WIDTH: f32 = 820.0;
const MIN_HEIGHT: f32 = 520.0;
/// The pause after the last change before it is written.
const SAVE_DELAY: f64 = 0.4;
/// How long a notice that something worked stays.
const NOTICE_SECONDS: f64 = 2.6;
const FAILURE_SECONDS: f64 = 6.0;
/// How long a setting found by search stays marked.
const HIGHLIGHT_SECONDS: f64 = 1.8;
/// How often the file is read again, for changes made elsewhere.
const RELOAD_SECONDS: f64 = 2.0;
/// How long a copy button says it worked.
const COPIED_SECONDS: f64 = 2.0;
/// How often the shortcut listener's report is read while its page is open.
const HEALTH_SECONDS: f64 = 1.0;
/// Time for the window to minimise before the capture menu reads the screen.
const CAPTURE_DELAY: f64 = 0.15;

/// Rune draws Settings unless this process was asked for the GTK window.
pub(super) fn selected() -> bool {
    !std::env::var(BACKEND_ENV).is_ok_and(|backend| backend.eq_ignore_ascii_case("gtk"))
}

/// The pages, in the sidebar's order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    General,
    Shortcuts,
    QuickAccess,
    Recording,
    Screenshots,
    Annotate,
    Cloud,
    Usage,
    Studio,
    Advanced,
    About,
}

/// The sidebar's headings and what sits under each.
const GROUPS: [(Group, &[Page]); 3] = [
    (Group::Personal, &[Page::General, Page::Shortcuts]),
    (
        Group::Capture,
        &[
            Page::QuickAccess,
            Page::Recording,
            Page::Screenshots,
            Page::Annotate,
        ],
    ),
    (
        Group::App,
        &[
            Page::Cloud,
            Page::Usage,
            Page::Studio,
            Page::Advanced,
            Page::About,
        ],
    ),
];

#[derive(Clone, Copy)]
enum Group {
    Personal,
    Capture,
    App,
}

impl Group {
    fn title(self) -> String {
        match self {
            Self::Personal => t("Personal"),
            Self::Capture => t("Capture"),
            Self::App => t("ApexShot"),
        }
    }
}

impl Page {
    const ALL: [Self; 11] = [
        Self::General,
        Self::Shortcuts,
        Self::QuickAccess,
        Self::Recording,
        Self::Screenshots,
        Self::Annotate,
        Self::Cloud,
        Self::Usage,
        Self::Studio,
        Self::Advanced,
        Self::About,
    ];

    fn title(self) -> String {
        match self {
            Self::General => t("General"),
            Self::Shortcuts => t("Shortcuts"),
            Self::QuickAccess => t("Quick Access"),
            Self::Recording => t("Recording"),
            Self::Screenshots => t("Screenshots"),
            Self::Annotate => t("Annotate"),
            Self::Cloud => t("Cloud"),
            Self::Usage => t("Usage"),
            Self::Studio => t("Studio"),
            Self::Advanced => t("Advanced"),
            Self::About => t("About"),
        }
    }

    fn icon(self) -> Glyph {
        match self {
            Self::General => Glyph::Settings,
            Self::Shortcuts => Glyph::Keyboard,
            Self::QuickAccess => Glyph::PictureInPicture2,
            Self::Recording => Glyph::Video,
            Self::Screenshots => Glyph::Camera,
            Self::Annotate => Glyph::PenTool,
            Self::Cloud => Glyph::Cloud,
            Self::Usage => Glyph::ChartColumn,
            Self::Studio => Glyph::Clapperboard,
            Self::Advanced => Glyph::SlidersHorizontal,
            Self::About => Glyph::Info,
        }
    }
}

/// The settings that are typed, each with its own text field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    ScreenshotFolder,
    VideoFolder,
    FilenamePattern,
    XbackboneUrl,
    XbackboneToken,
}

impl Field {
    const ALL: [Self; 5] = [
        Self::ScreenshotFolder,
        Self::VideoFolder,
        Self::FilenamePattern,
        Self::XbackboneUrl,
        Self::XbackboneToken,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::ScreenshotFolder => "screenshot-folder",
            Self::VideoFolder => "video-folder",
            Self::FilenamePattern => "filename-pattern",
            Self::XbackboneUrl => "xbackbone-url",
            Self::XbackboneToken => "xbackbone-token",
        }
    }

    /// What ApexShot uses while nothing is chosen, shown as if it were.
    fn fallback(self) -> String {
        let folder = match self {
            Self::ScreenshotFolder => SaveConfig::default().get_output_dir().ok(),
            Self::VideoFolder => Some(crate::recording::recording_output_dir(&Default::default())),
            _ => None,
        };
        folder
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The text its field shows for `config`.
    fn shown(self, config: &AppConfig) -> String {
        match self.value(config) {
            "" => self.fallback(),
            value => value.to_string(),
        }
    }

    fn placeholder(self) -> String {
        match self {
            Self::ScreenshotFolder | Self::VideoFolder => self.fallback(),
            Self::FilenamePattern => t("Filename pattern"),
            Self::XbackboneUrl => "https://files.example.com".to_string(),
            Self::XbackboneToken => t("Paste your XBackBone API token"),
        }
    }

    fn value(self, config: &AppConfig) -> &str {
        match self {
            Self::ScreenshotFolder => &config.screenshot_export_location,
            Self::VideoFolder => &config.video_export_location,
            Self::FilenamePattern => &config.rec_filename_pattern,
            Self::XbackboneUrl => &config.xbackbone_url,
            Self::XbackboneToken => &config.xbackbone_api_token,
        }
    }

    fn set(self, config: &mut AppConfig, value: String) {
        match self {
            Self::ScreenshotFolder => config.screenshot_export_location = value,
            Self::VideoFolder => config.video_export_location = value,
            Self::FilenamePattern => config.rec_filename_pattern = value,
            Self::XbackboneUrl => config.xbackbone_url = value,
            Self::XbackboneToken => config.xbackbone_api_token = value,
        }
    }
}

/// Everything the window does outside itself, so tests can stand in for it.
#[derive(Clone, Copy)]
struct Services {
    /// The settings as the window should show them.
    load: fn() -> AppConfig,
    /// Write them and apply what changed. The names are the rows edited.
    apply: fn(&AppConfig, &mut SaveState, &[&'static str]) -> anyhow::Result<()>,
    /// The account or the license changed beside the settings.
    account_changed: fn(),
    desktop: fn() -> Desktop,
    spawn: fn(Box<dyn FnOnce() + Send>),
    /// Run the capture menu to its end and report its exit code.
    quick_capture: fn() -> Option<i32>,
    open_url: fn(&str),
    copy: fn(&str) -> bool,
    /// Pause the global hotkeys while a shortcut is being recorded.
    suppress_hotkeys: fn(bool),
    /// Which global shortcuts failed to register, where that can be told.
    /// None keeps what was last said.
    shortcut_health: fn(&AppConfig) -> Option<ShortcutHealth>,
    /// The cameras a recording can use. Slow, so asked off the window thread.
    cameras: fn() -> Vec<String>,
    /// A newer release to offer. Slow, so asked off the window thread.
    update: fn() -> Option<Update>,
    /// The combinations the desktop already uses.
    desktop_bindings: fn() -> Vec<(Combo, String)>,
    cloud: cloud_page::Services,
    /// Ask the Cloud for the account's usage.
    usage: fn(&mut AppConfig) -> Result<UsageSnapshot, UsageError>,
    studio: studio_page::Services,
}

impl Services {
    fn system() -> Self {
        Self {
            load: platform::load,
            apply: platform::apply,
            account_changed: platform::account_changed,
            desktop: platform::desktop,
            spawn: |job| {
                std::thread::spawn(job);
            },
            quick_capture: platform::quick_capture,
            open_url: |url| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let _ = crate::utils::open::open_url(&url);
                });
            },
            copy: |text| crate::utils::clipboard::copy_text_to_clipboard(text).is_ok(),
            suppress_hotkeys: |suppressed| {
                let _ = super::shortcuts::request_hotkey_suppressed(suppressed);
            },
            shortcut_health: platform::shortcut_health,
            cameras: platform::cameras,
            update: platform::update,
            desktop_bindings: crate::hotkeys::conflicts::desktop_bindings,
            cloud: cloud_page::Services::system(),
            usage: crate::cloud::usage::fetch,
            studio: studio_page::Services::system(),
        }
    }
}

/// The system would not make one change. It is given up, so that it cannot
/// fail every save after it.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))] // Only Windows turns one down.
pub(super) struct Refused {
    /// The row whose change was turned down.
    pub row: &'static str,
    pub why: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for Refused {}

/// What worker threads report back.
enum Message {
    CaptureEnded(Option<i32>),
    Usage {
        generation: u64,
        /// The account asked about, after any token refresh.
        session: (String, String),
        result: Result<UsageSnapshot, UsageError>,
    },
    Studio(studio_page::Message),
    Cloud(cloud_page::Message),
    Cameras(Vec<String>),
    Update(Option<Update>),
    DesktopBindings(Vec<(Combo, String)>),
}

/// The usage page's answers, kept while the window is open.
#[derive(Default)]
struct Usage {
    request: RequestState,
    /// The last good readings and when they arrived.
    shown: Option<(Readings, String)>,
    error: Option<UsageError>,
    /// A refresh failed and `shown` is from before it.
    stale: bool,
}

type Edit = Box<dyn Fn(&mut AppConfig)>;
/// A row, and the box within it for rows that have several.
type Setting = (&'static str, &'static str);

struct Toast {
    title: String,
    detail: Option<String>,
    failed: bool,
    until: f64,
}

#[derive(Default)]
struct Search {
    query: TextEdit,
    selected: usize,
}

struct State {
    services: Services,
    desktop: Desktop,
    saver: SaveState,
    /// The file with the unwritten edits on top.
    config: AppConfig,
    /// Changes not yet written, one per setting, oldest first.
    edits: Vec<(Setting, Edit)>,
    save_due: Option<f64>,
    save_error: Option<String>,
    toast: Option<Toast>,
    page: Page,
    /// The row whose dropdown is open.
    menu: Option<&'static str>,
    search: Option<Search>,
    highlight: Option<(&'static str, f64)>,
    fields: [TextEdit; 5],
    usage: Usage,
    studio: studio_page::Studio,
    cloud: cloud_page::Cloud,
    /// The shortcut being recorded.
    capture: Option<shortcuts_page::Capture>,
    health: ShortcutHealth,
    health_due: f64,
    /// A newer release, until it is answered.
    update: Option<Update>,
    desktop_bindings: Vec<(Combo, String)>,
    /// The desktop's shortcuts are being held off for a recording.
    inhibiting: bool,
    /// The copy button that says it worked, until the time.
    copied: Option<(&'static str, f64)>,
    /// The Cloud connect link asked for a sign-in before the window was up.
    connect_requested: bool,
    capture_due: Option<f64>,
    reload_due: f64,
    clock: f64,
    sender: mpsc::Sender<Message>,
    inbox: mpsc::Receiver<Message>,
    waker: Option<Waker>,
    /// Raised when the process is asked to stop, as an update does.
    terminate: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl State {
    fn new(services: Services) -> Self {
        let config = (services.load)();
        let (sender, inbox) = mpsc::channel();
        let fields = Field::ALL.map(|field| TextEdit::new(field.shown(&config)));
        Self {
            services,
            desktop: (services.desktop)(),
            saver: SaveState::new(config.clone()),
            config,
            edits: Vec::new(),
            save_due: None,
            save_error: None,
            toast: None,
            page: Page::General,
            menu: None,
            search: None,
            highlight: None,
            fields,
            usage: Usage::default(),
            studio: Default::default(),
            cloud: Default::default(),
            capture: None,
            health: ShortcutHealth::default(),
            health_due: 0.0,
            update: None,
            desktop_bindings: Vec::new(),
            inhibiting: false,
            copied: None,
            connect_requested: false,
            capture_due: None,
            reload_due: RELOAD_SECONDS,
            clock: 0.0,
            sender,
            inbox,
            waker: None,
            terminate: None,
        }
    }

    fn forced_dark(&self) -> Option<bool> {
        self.config.forced_dark_theme()
    }

    fn field(&self, field: Field) -> &TextEdit {
        &self.fields[field as usize]
    }

    fn field_mut(&mut self, field: Field) -> &mut TextEdit {
        &mut self.fields[field as usize]
    }

    /// Show a change at once and write it after a pause.
    fn edit(&mut self, key: Setting, tx: &mut Tx, edit: impl Fn(&mut AppConfig) + 'static) {
        edit(&mut self.config);
        self.edits.retain(|(edited, _)| *edited != key);
        self.edits.push((key, Box::new(edit)));
        let due = tx.clock() + SAVE_DELAY;
        self.save_due = Some(due);
        tx.wake_at(due);
    }

    /// Take a field's text as its setting.
    fn typed(&mut self, field: Field, tx: &mut Tx) {
        let value = self.field(field).text.clone();
        if matches!(field, Field::XbackboneUrl | Field::XbackboneToken) {
            self.cloud.test_result = None;
        }
        self.edit((field.id(), ""), tx, move |config| {
            field.set(config, value.clone())
        });
    }

    fn set_field(&mut self, field: Field, value: String, tx: &mut Tx) {
        self.field_mut(field).replace_text(value);
        self.typed(field, tx);
    }

    /// Write the pending edits onto the file as it is now. True when nothing is
    /// left to write.
    fn save(&mut self) -> bool {
        self.save_due = None;
        if self.edits.is_empty() {
            return true;
        }
        let mut config = (self.services.load)();
        actions::drop_legacy_fields(&mut config);
        for (_, edit) in &self.edits {
            edit(&mut config);
        }
        let config = config.sanitized();
        let edited: Vec<&'static str> = self.edits.iter().map(|((id, _), _)| *id).collect();
        match (self.services.apply)(&config, &mut self.saver, &edited) {
            Ok(()) => {
                self.config = config;
                let detail = self.describe_edits();
                self.edits.clear();
                self.save_error = None;
                self.show_toast(t("Settings saved"), detail, false, NOTICE_SECONDS);
                true
            }
            Err(error) => {
                eprintln!("[settings] Save failed: {error:#}");
                let message = super::format_save_error(&error);
                let message = tfmt("Save failed: {message}", &[("message", &message)]);
                if let Some(refused) = error.downcast_ref::<Refused>() {
                    self.edits.retain(|((id, _), _)| *id != refused.row);
                    let rest = self.save();
                    // Show the switch as the system has it.
                    self.reload();
                    if rest {
                        self.show_toast(message, None, true, FAILURE_SECONDS);
                    }
                    return rest;
                }
                self.save_error = Some(message);
                false
            }
        }
    }

    /// What the written changes were, in the words of their rows.
    fn describe_edits(&self) -> Option<String> {
        let rows: Vec<pages::Row> = Page::ALL
            .into_iter()
            .flat_map(|page| pages::sections(page, &self.config, &self.desktop))
            .flat_map(|section| section.rows)
            .collect();
        let changed: Vec<(&pages::Row, &str)> = self
            .edits
            .iter()
            .filter_map(|((id, sub), _)| {
                let row = rows.iter().find(|row| row.id == *id)?;
                Some((row, *sub))
            })
            .collect();
        match changed.as_slice() {
            [] => None,
            [(row, sub)] => Some(match pages::value_words(&row.control, sub) {
                Some(value) => format!("{} · {value}", row.title),
                None => row.title.clone(),
            }),
            many => Some(
                many.iter()
                    .map(|(row, _)| row.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        }
    }

    fn show_toast(&mut self, title: String, detail: Option<String>, failed: bool, seconds: f64) {
        self.toast = Some(Toast {
            title,
            detail,
            failed,
            until: self.clock + seconds,
        });
    }

    /// Write what is pending and wait for the daemon to catch up. False leaves
    /// the window open so nothing is lost.
    fn finish(&mut self) -> bool {
        self.end_capture();
        if !self.save() {
            return false;
        }
        self.saver.finish_runtime_updates();
        true
    }

    fn close(&mut self, tx: &mut Tx) {
        if self.finish() {
            tx.close_window();
        }
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.menu = None;
        self.search = None;
        self.highlight = None;
        self.end_capture();
        self.close_sign_in();
        match page {
            Page::Usage => self.refresh_usage(),
            Page::Studio => self.read_studio(),
            Page::Shortcuts => {
                self.read_health();
                self.health_due = self.clock + HEALTH_SECONDS;
            }
            _ => {}
        }
    }

    /// Run `job` off the window thread; it answers through the channel.
    fn background(&self, job: impl FnOnce() -> Message + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        (self.services.spawn)(Box::new(move || {
            if sender.send(job()).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    /// Ask once for what takes a while to find out.
    fn look_around(&mut self) {
        let (cameras, update) = (self.services.cameras, self.services.update);
        self.background(move || Message::Cameras(cameras()));
        self.background(move || Message::Update(update()));
    }

    fn install_update(&mut self) {
        if let Some(update) = self.update.take() {
            (update.snooze)(&update.version);
            (update.install)(&update.version);
        }
    }

    fn open_release_notes(&mut self) {
        if let Some(notes) = self
            .update
            .as_ref()
            .and_then(|update| update.notes.as_deref())
        {
            (self.services.open_url)(notes);
        }
    }

    fn dismiss_update(&mut self) {
        if let Some(update) = self.update.take() {
            (update.snooze)(&update.version);
        }
    }

    /// Ask for the account's usage, unless an answer for it is on the way.
    fn refresh_usage(&mut self) {
        let mut config = (self.services.load)();
        let session = session_key(&config);
        if !is_cloud_logged_in(&config) {
            self.usage.request.invalidate();
            self.usage.request.session = session;
            self.usage.shown = None;
            return;
        }
        if self.usage.request.session != session {
            self.usage.shown = None;
        }
        let Some(generation) = self.usage.request.begin(session) else {
            return;
        };
        self.usage.error = None;
        self.usage.stale = false;
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        let fetch = self.services.usage;
        (self.services.spawn)(Box::new(move || {
            let result = fetch(&mut config);
            let message = Message::Usage {
                generation,
                session: session_key(&config),
                result,
            };
            if sender.send(message).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    fn usage_answered(
        &mut self,
        generation: u64,
        session: (String, String),
        result: Result<UsageSnapshot, UsageError>,
    ) {
        if !self.usage.request.complete(generation) {
            return;
        }
        // Signed out or switched accounts while waiting: ask again.
        let current = (self.services.load)();
        if !is_cloud_logged_in(&current) || session_key(&current) != session {
            self.refresh_usage();
            return;
        }
        self.usage.request.session = session;
        match result {
            Ok(snapshot) => {
                let updated = chrono::Local::now().format("%b %-d, %H:%M").to_string();
                self.usage.shown = Some((Readings::of(&snapshot), updated));
            }
            Err(UsageError::Unavailable) if self.usage.shown.is_some() => self.usage.stale = true,
            Err(error) => {
                self.usage.shown = None;
                self.usage.error = Some(error);
            }
        }
    }

    /// Show what search found and mark it.
    fn reveal(&mut self, page: Page, row: Option<&'static str>, tx: &mut Tx) {
        self.go(page);
        if let Some(row) = row {
            let until = tx.clock() + HIGHLIGHT_SECONDS;
            self.highlight = Some((row, until));
            tx.scroll_into_view(format!("row-{row}"));
            tx.wake_at(until);
        }
    }

    fn open_search(&mut self, tx: &mut Tx) {
        self.menu = None;
        self.search = Some(Search::default());
        tx.focus_when_shown("search-input", false);
    }

    fn search_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(search) = &self.search else {
            return false;
        };
        let hits = search::results(&search.query.text, &self.config, &self.desktop);
        let selected = search.selected.min(hits.len().saturating_sub(1));
        match event.key {
            Key::Escape => self.search = None,
            Key::Enter => {
                if let Some(hit) = hits.get(selected) {
                    self.reveal(hit.page, hit.row, tx);
                }
            }
            Key::Up | Key::Down => {
                let next = if event.key == Key::Up {
                    selected.saturating_sub(1)
                } else {
                    (selected + 1).min(hits.len().saturating_sub(1))
                };
                if let Some(search) = &mut self.search {
                    search.selected = next;
                }
            }
            _ => return false,
        }
        true
    }

    fn choose_folder(&mut self, field: Field, tx: &mut Tx) {
        let title = if field == Field::VideoFolder {
            t("Select video save location")
        } else {
            t("Select screenshot save location")
        };
        let current = std::path::PathBuf::from(field.value(&self.config));
        let options = FileDialogOptions {
            title,
            directory: current.is_dir().then_some(current),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, move |s: &mut State, result, tx| {
            if let Ok(Some(path)) = result {
                s.set_field(field, path.to_string_lossy().into_owned(), tx);
            }
        });
    }

    /// Minimise, then run the capture menu once the window is out of the way.
    fn quick_capture(&mut self, tx: &mut Tx) {
        tx.minimize();
        let due = tx.clock() + CAPTURE_DELAY;
        self.capture_due = Some(due);
        tx.wake_at(due);
    }

    fn run_capture(&self) {
        let capture = self.services.quick_capture;
        self.background(move || Message::CaptureEnded(capture()));
    }

    /// Pick up changes made elsewhere while nothing here is waiting to be
    /// written.
    fn reload(&mut self) -> bool {
        if !self.edits.is_empty() {
            return false;
        }
        let config = (self.services.load)();
        // Text being typed is kept; an idle field follows the file.
        let mut changed = false;
        for field in Field::ALL {
            if field.value(&config) == field.value(&self.config) {
                continue;
            }
            let value = field.shown(&config);
            if value != self.field(field).text {
                self.field_mut(field).replace_text(value);
                changed = true;
            }
        }
        changed |= serde_json::to_string(&config).ok() != serde_json::to_string(&self.config).ok();
        let switched =
            self.page == Page::Usage && session_key(&config) != self.usage.request.session;
        self.config = config;
        if switched {
            self.refresh_usage();
        }
        changed
    }

    /// One turn of the window's own work: answers from workers and due timers.
    fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.clock = now;
        let mut changed = false;
        while let Ok(message) = self.inbox.try_recv() {
            match message {
                Message::CaptureEnded(code) if super::capture_exit_is_failure(code) => {
                    tx.focus_window("main");
                    self.show_toast(
                        t("Could not start Quick Capture. Run `apexshot capture menu` from a terminal."),
                        None,
                        true,
                        FAILURE_SECONDS,
                    );
                    changed = true;
                }
                Message::CaptureEnded(_) => {}
                Message::Usage {
                    generation,
                    session,
                    result,
                } => {
                    self.usage_answered(generation, session, result);
                    changed = true;
                }
                Message::Studio(message) => {
                    self.studio_answered(message, tx);
                    changed = true;
                }
                Message::Cloud(message) => {
                    self.cloud_answered(message, tx);
                    changed = true;
                }
                Message::Cameras(cameras) => {
                    changed |= cameras != self.desktop.cameras;
                    self.desktop.cameras = cameras;
                }
                Message::Update(update) => {
                    changed |= update.is_some();
                    self.update = update;
                }
                Message::DesktopBindings(bindings) => self.desktop_bindings = bindings,
            }
        }
        if self.page == Page::Shortcuts {
            if now >= self.health_due {
                self.health_due = now + HEALTH_SECONDS;
                changed |= self.read_health();
            }
            tx.wake_at(self.health_due);
        }
        if self.save_due.is_some_and(|due| now >= due) {
            self.save();
            changed = true;
        }
        if self.capture_due.is_some_and(|due| now >= due) {
            self.capture_due = None;
            self.run_capture();
        }
        changed |= self.run_sign_in_timers(now, tx);
        changed |= self.run_capture_timers(now, tx);
        changed |= self.expire_copied(now, tx);
        if self.toast.as_ref().is_some_and(|toast| now >= toast.until) {
            self.toast = None;
            changed = true;
        }
        if self.highlight.is_some_and(|(_, until)| now >= until) {
            self.highlight = None;
            changed = true;
        }
        if now >= self.reload_due {
            self.reload_due = now + RELOAD_SECONDS;
            changed |= self.reload();
        }
        if let Some(toast) = &self.toast {
            tx.wake_at(toast.until);
        }
        tx.wake_at(self.reload_due);
        changed
    }
}

impl State {
    fn copy_value(&mut self, which: &'static str, value: Option<String>, tx: &mut Tx) {
        if value.is_some_and(|value| (self.services.copy)(&value)) {
            let until = tx.clock() + COPIED_SECONDS;
            self.copied = Some((which, until));
            tx.wake_at(until);
        }
    }

    /// Put a copy button's own label back once it has said "Copied".
    fn expire_copied(&mut self, now: f64, tx: &mut Tx) -> bool {
        match self.copied {
            Some((_, until)) if now >= until => {
                self.copied = None;
                true
            }
            Some((_, until)) => {
                tx.wake_at(until);
                false
            }
            None => false,
        }
    }
}

/// Keys go to the shortcut card while it is open, ahead of everything else.
fn capture_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let base = tx.key_base();
    s.captured_key(event, base, tx)
}

/// The shortcut popover draws the modifiers as they are held.
fn modifiers_changed(s: &mut State, mods: Mods, _: &mut Tx) {
    s.modifiers_changed(mods);
}

/// A later launch's link.
fn open_link(s: &mut State, url: &str, tx: &mut Tx) {
    if classify_link(url) == AppLink::CloudConnect {
        s.connect_from_link();
    }
    tx.focus_window("main");
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let stop = s
        .terminate
        .as_ref()
        .is_some_and(|asked| asked.swap(false, std::sync::atomic::Ordering::SeqCst));
    if stop && close_request(s, tx) == CloseResponse::Close {
        tx.close_window();
    }
    s.tick(now, tx)
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('k') || event.is_command('f') {
        s.open_search(tx);
        return true;
    }
    if event.key == Key::Escape && (s.search.is_some() || s.menu.is_some()) {
        s.search = None;
        s.menu = None;
        return true;
    }
    false
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((MIN_WIDTH, MIN_HEIGHT)),
        poll: Some(poll),
        on_key: Some(on_key),
        setup: Some(|s: &mut State, waker| {
            let wake = waker.clone();
            s.terminate = Some(crate::graceful_close::watch_sigterm(move || wake()));
            s.waker = Some(waker);
            s.look_around();
            if std::mem::take(&mut s.connect_requested) {
                s.connect_from_link();
            }
        }),
        ..AppSpec::without_init(t("ApexShot Settings"), (WIDTH, HEIGHT), view::view)
    }
}

fn close_request(s: &mut State, _: &mut Tx) -> CloseResponse {
    if s.finish() {
        CloseResponse::Close
    } else {
        CloseResponse::Defer
    }
}

/// Open Settings on `page` and return when its window closes. A launch while
/// it is already open hands over to that window and returns at once.
pub(super) fn run(page: InitialPage) {
    let instance = format!("{}.rune_settings", crate::app_identity::app_id());
    if !rune::single_instance(&instance) {
        return;
    }
    platform::opened();
    // Rune would otherwise end the process as the window closes, ahead of
    // `closed`.
    rune::orderly_exit();
    let mut state = State::new(Services::system());
    match page {
        InitialPage::Default => {}
        InitialPage::Studio => state.go(Page::Studio),
        InitialPage::Cloud => {
            state.go(Page::Cloud);
            state.connect_requested = true;
        }
    }
    App::new(spec())
        .with_state(state)
        .app_id(crate::app_identity::app_id())
        .titlebar(
            Titlebar::new(view::HEADER_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
        .on_key_capture(capture_key)
        .on_modifiers(modifiers_changed)
        .on_open_url(open_link)
        .on_close_request(close_request)
        .on_ready(|_| platform::ready())
        .run();
    platform::closed();
}
