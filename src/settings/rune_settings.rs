//! Experimental Rune port of Settings.
//!
//! Built with the `rune-settings` feature and selected with
//! `APEXSHOT_SETTINGS_BACKEND=rune`; the GTK window stays the default while
//! this one is brought to parity. General, Quick Access, Recording,
//! Screenshots, Annotate, Usage, Studio, Advanced and About are ported.
//! Shortcuts and Cloud still open in the GTK window.
//!
//! Saving keeps the GTK window's rules: a change is written after a short
//! pause, on top of the file as it is then, and hotkeys, login startup and the
//! daemon follow through the same code.

mod about_page;
mod controls;
mod icons;
mod pages;
mod search;
mod studio_page;
#[cfg(test)]
mod tests;
mod usage_page;
mod view;

use std::sync::mpsc;

use rune::{
    App, AppSpec, CloseResponse, FileDialogOptions, Key, KeyEvent, TextEdit, Titlebar, Tx, Waker,
};

use self::icons::Glyph;
use self::pages::Desktop;
use super::actions::{self, SaveState};
use super::usage::{session_key, Readings, RequestState};
use crate::cloud::usage::{UsageError, UsageSnapshot};
use crate::config::{is_cloud_logged_in, load_config, AppConfig};
use crate::i18n::{t, tfmt};

const BACKEND_ENV: &str = "APEXSHOT_SETTINGS_BACKEND";

const WIDTH: f32 = 980.0;
const HEIGHT: f32 = 680.0;
const MIN_WIDTH: f32 = 820.0;
const MIN_HEIGHT: f32 = 520.0;
/// The pause after the last change before it is written.
const SAVE_DELAY: f64 = 0.4;
const SAVED_SECONDS: f64 = 1.4;
const FAILURE_SECONDS: f64 = 6.0;
/// How long a setting found by search stays marked.
const HIGHLIGHT_SECONDS: f64 = 1.8;
/// How often the file is read again, for changes made elsewhere.
const RELOAD_SECONDS: f64 = 2.0;
/// Time for the window to minimise before the capture menu reads the screen.
const CAPTURE_DELAY: f64 = 0.15;

/// Whether this process was asked to draw Settings with Rune.
pub(super) fn selected() -> bool {
    std::env::var(BACKEND_ENV).is_ok_and(|backend| backend.eq_ignore_ascii_case("rune"))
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

    /// Whether this window draws the page itself.
    fn ported(self) -> bool {
        !matches!(self, Self::Shortcuts | Self::Cloud)
    }
}

/// The settings that are typed, each with its own text field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    ScreenshotFolder,
    VideoFolder,
    FilenamePattern,
}

impl Field {
    const ALL: [Self; 3] = [
        Self::ScreenshotFolder,
        Self::VideoFolder,
        Self::FilenamePattern,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::ScreenshotFolder => "screenshot-folder",
            Self::VideoFolder => "video-folder",
            Self::FilenamePattern => "filename-pattern",
        }
    }

    fn value(self, config: &AppConfig) -> &str {
        match self {
            Self::ScreenshotFolder => &config.screenshot_export_location,
            Self::VideoFolder => &config.video_export_location,
            Self::FilenamePattern => &config.rec_filename_pattern,
        }
    }

    fn set(self, config: &mut AppConfig, value: String) {
        match self {
            Self::ScreenshotFolder => config.screenshot_export_location = value,
            Self::VideoFolder => config.video_export_location = value,
            Self::FilenamePattern => config.rec_filename_pattern = value,
        }
    }
}

/// Everything the window does outside itself, so tests can stand in for it.
#[derive(Clone, Copy)]
struct Services {
    /// The settings as the window should show them.
    load: fn() -> AppConfig,
    /// Write them and apply what changed.
    apply: fn(&AppConfig, &mut SaveState) -> anyhow::Result<()>,
    desktop: fn() -> Desktop,
    spawn: fn(Box<dyn FnOnce() + Send>),
    /// Run the capture menu to its end and report its exit code.
    quick_capture: fn() -> Option<i32>,
    open_url: fn(&str),
    /// Start the GTK settings window.
    open_classic: fn() -> std::io::Result<()>,
    /// Ask the Cloud for the account's usage.
    usage: fn(&mut AppConfig) -> Result<UsageSnapshot, UsageError>,
    studio: studio_page::Services,
}

fn load_for_display() -> AppConfig {
    let mut config = load_config().sanitized();
    // Show the real login-startup state: a packaged install starts from its
    // system entry whatever the saved setting says.
    config.start_at_login = super::windowing::effective_start_at_login(config.start_at_login);
    if crate::app_identity::portal_only() {
        config.rec_notifications = false;
    }
    config
}

impl Services {
    fn system() -> Self {
        Self {
            load: load_for_display,
            apply: |config, state| actions::apply_config(config, state).map(|_| ()),
            desktop: || Desktop {
                custom_shutter_sound: crate::capture_overlay::supports_custom_shutter_sound(),
                portal_only: crate::app_identity::portal_only(),
            },
            spawn: |job| {
                std::thread::spawn(job);
            },
            quick_capture: || match super::spawn_quick_capture() {
                Ok(exit) => exit.recv().ok().flatten(),
                Err(error) => {
                    eprintln!("[settings] Failed to start Quick Capture: {error}");
                    None
                }
            },
            open_url: |url| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let _ = crate::utils::open::open_url(&url);
                });
            },
            open_classic: || {
                let exe = std::env::current_exe()?;
                std::process::Command::new(exe)
                    .env_remove(BACKEND_ENV)
                    .spawn()
                    .map(|_| ())
            },
            usage: crate::cloud::usage::fetch,
            studio: studio_page::Services::system(),
        }
    }
}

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
    text: String,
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
    fields: [TextEdit; 3],
    usage: Usage,
    studio: studio_page::Studio,
    capture_due: Option<f64>,
    reload_due: f64,
    clock: f64,
    sender: mpsc::Sender<Message>,
    inbox: mpsc::Receiver<Message>,
    waker: Option<Waker>,
}

impl State {
    fn new(services: Services) -> Self {
        let config = (services.load)();
        let (sender, inbox) = mpsc::channel();
        let fields = Field::ALL.map(|field| TextEdit::new(field.value(&config)));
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
            capture_due: None,
            reload_due: RELOAD_SECONDS,
            clock: 0.0,
            sender,
            inbox,
            waker: None,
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
        match (self.services.apply)(&config, &mut self.saver) {
            Ok(()) => {
                self.edits.clear();
                self.config = config;
                self.save_error = None;
                self.show_toast(t("Saved"), false, SAVED_SECONDS);
                true
            }
            Err(error) => {
                eprintln!("[settings] Save failed: {error:#}");
                let message = super::format_save_error(&error);
                self.save_error = Some(tfmt("Save failed: {message}", &[("message", &message)]));
                false
            }
        }
    }

    fn show_toast(&mut self, text: String, failed: bool, seconds: f64) {
        self.toast = Some(Toast {
            text,
            failed,
            until: self.clock + seconds,
        });
    }

    /// Write what is pending and wait for the daemon to catch up. False leaves
    /// the window open so nothing is lost.
    fn finish(&mut self) -> bool {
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

    fn open_classic(&mut self, tx: &mut Tx) {
        // Written first, so the GTK window starts from these settings.
        if !self.finish() {
            return;
        }
        match (self.services.open_classic)() {
            Ok(()) => tx.close_window(),
            Err(error) => {
                eprintln!("[settings] Failed to open the classic window: {error}");
                self.clock = tx.clock();
                self.show_toast(error.to_string(), true, FAILURE_SECONDS);
            }
        }
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.menu = None;
        self.search = None;
        self.highlight = None;
        match page {
            Page::Usage => self.refresh_usage(),
            Page::Studio => self.read_studio(),
            _ => {}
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
        let hits = search::results(&search.query.text, &self.config, self.desktop);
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
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        let capture = self.services.quick_capture;
        (self.services.spawn)(Box::new(move || {
            let code = capture();
            if sender.send(Message::CaptureEnded(code)).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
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
            let value = field.value(&config);
            if value != self.field(field).text && value != field.value(&self.config) {
                let value = value.to_string();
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
            }
        }
        if self.save_due.is_some_and(|due| now >= due) {
            self.save();
            changed = true;
        }
        if self.capture_due.is_some_and(|due| now >= due) {
            self.capture_due = None;
            self.run_capture();
        }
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

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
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
        setup: Some(|s: &mut State, waker| s.waker = Some(waker)),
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

/// Open Settings and return when its window closes, on the Studio page when
/// asked. A launch while it is already open brings that window forward and
/// returns at once.
pub(super) fn run(studio: bool) {
    let instance = format!("{}.rune_settings", crate::app_identity::app_id());
    if !rune::single_instance(&instance) {
        return;
    }
    let _ = crate::daemon::start_daemon_subprocess();
    let mut state = State::new(Services::system());
    if studio {
        state.go(Page::Studio);
    }
    App::new(spec())
        .with_state(state)
        .app_id(crate::app_identity::app_id())
        .titlebar(
            Titlebar::new(view::HEADER_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
        .on_close_request(close_request)
        .on_ready(|_| {
            crate::launch_telemetry::report_rune_window_shown(
                crate::launch_telemetry::LaunchWindow::Settings,
            );
        })
        .run();
}
