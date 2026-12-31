//! Experimental Rune port of History, redesigned: a sidebar of libraries with
//! their counts, a grid grouped by date, and a panel that previews the chosen
//! item and holds its actions, so nothing is hidden behind a right-click.
//!
//! Built with the `rune-history` feature and selected with
//! `APEXSHOT_HISTORY_BACKEND=rune`; the GTK window stays the default while
//! this one is tried out. Listing, thumbnails and every action are the GTK
//! window's own.
//!
//! The Windows build compiles this file too; what differs between the two is
//! in each build's `rune_platform`.

#[path = "rune_history/model.rs"]
mod model;
#[cfg(test)]
#[path = "rune_history/tests.rs"]
mod tests;
#[path = "rune_history/view.rs"]
mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::SystemTime;

use rune::{App, AppSpec, Key, KeyEvent, Pixels, TextEdit, Titlebar, Tx, Waker};

use self::model::{Action, Item, Section};
use super::edits::EditsKind;
use super::rune_platform as platform;
use super::scan::{self, MediaKind};
use super::thumbnails::{self, ThumbnailReady, ThumbnailRequest, ThumbnailSource};
use crate::cloud::listing::{UploadsPage, UploadsPager, DEFAULT_PAGE_SIZE};
use crate::config::{is_cloud_logged_in, load_config, resolve_cloud_backend_url, AppConfig};
use crate::i18n::{t, tfmt};
use crate::rune_ui::Update;

const BACKEND_ENV: &str = "APEXSHOT_HISTORY_BACKEND";

const WIDTH: f32 = 1120.0;
const HEIGHT: f32 = 720.0;
const MIN_WIDTH: f32 = 860.0;
const MIN_HEIGHT: f32 = 540.0;
const NOTICE_SECONDS: f64 = 2.6;
const FAILURE_SECONDS: f64 = 6.0;
/// How often the settings file is read again, for a theme, language or account
/// changed elsewhere.
const RELOAD_SECONDS: f64 = 2.0;
/// The preview is decoded at twice the size of its box.
const PREVIEW_WIDTH: u32 = 560;
const PREVIEW_HEIGHT: u32 = 380;

/// Whether this process was asked to draw History with Rune.
pub(super) fn selected() -> bool {
    std::env::var(BACKEND_ENV).is_ok_and(|backend| backend.eq_ignore_ascii_case("rune"))
}

/// Pixels on their way from a worker thread.
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    fn from_image(image: image::DynamicImage) -> Self {
        let image = image.into_rgba8();
        Self {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        }
    }

    fn pixels(self) -> Pixels {
        Pixels::from_rgba(self.width, self.height, self.rgba)
    }
}

/// What the panel shows about the chosen item, beyond its listing.
#[derive(Default)]
struct PreviewData {
    picture: Option<Picture>,
    dimensions: Option<(u32, u32)>,
    seconds: Option<f64>,
}

struct Preview {
    key: String,
    picture: Option<Pixels>,
    dimensions: Option<(u32, u32)>,
    seconds: Option<f64>,
}

/// A local library as scanned, with the on-screen-text index for screenshots.
struct Listed {
    items: Vec<Item>,
    index: Option<apexshot_organizer::index::Index>,
}

type PageResult = (UploadsPager, Result<Option<UploadsPage>, String>);

/// Everything the window does outside itself, so tests can stand in for it.
#[derive(Clone, Copy)]
struct Services {
    scan: fn(Section) -> Listed,
    page: fn(UploadsPager, AppConfig) -> PageResult,
    perform: fn(Action, &Item) -> Result<String, String>,
    thumbnail: fn(ThumbnailRequest),
    preview: fn(&Item) -> PreviewData,
    config: fn() -> AppConfig,
    needs_sign_in: fn(&AppConfig) -> bool,
    /// Open Settings on the Cloud page with sign-in under way.
    connect: fn() -> std::io::Result<()>,
    update: fn() -> Option<Update>,
    open_url: fn(&str),
    spawn: fn(Box<dyn FnOnce() + Send>),
}

fn scan_library(section: Section) -> Listed {
    let config = load_config();
    let captures = |entries: Vec<scan::CaptureEntry>| entries.into_iter().map(Item::capture);
    let edits = |kind: EditsKind| {
        kind.list()
            .into_iter()
            .map(move |entry| Item::edit(kind, entry))
    };
    let index = (section == Section::Screenshots)
        .then(crate::config::organizer_index_path)
        .flatten()
        .and_then(|path| apexshot_organizer::index::Index::load(&path).ok());
    let items = match section {
        Section::Screenshots => captures(scan::scan_folder(
            &scan::screenshot_folder(&config),
            MediaKind::Image,
        ))
        .collect(),
        Section::Recordings => captures(platform::recordings(scan::scan_folder(
            &scan::recording_folder(&config),
            MediaKind::Video,
        )))
        .collect(),
        Section::MotionEdits => newest_first(
            edits(EditsKind::Motion)
                .chain(captures(platform::motion_exports()))
                .collect(),
        ),
        Section::VideoEdits => newest_first(edits(EditsKind::Video).collect()),
        Section::Cloud => Vec::new(),
    };
    Listed { items, index }
}

/// Edits are listed by their source's date, so the date headings run in order.
fn newest_first(mut items: Vec<Item>) -> Vec<Item> {
    items.sort_by_key(|item| std::cmp::Reverse(item.when));
    items
}

fn perform(action: Action, item: &Item) -> Result<String, String> {
    use super::actions;
    use model::Source;
    let link = || item.share_url().unwrap_or_default();
    match (&item.source, action) {
        (Source::Capture(entry), Action::Editor) => actions::open_in_apexshot_editor(entry),
        (Source::Capture(entry), Action::Open) => actions::open_in_default_app(entry),
        (Source::Capture(entry), Action::Copy) => actions::copy_to_clipboard(entry),
        (Source::Capture(entry), Action::Reveal) => actions::reveal_in_file_manager(entry),
        (Source::Capture(entry), Action::Upload) => actions::upload_to_cloud(entry),
        (Source::Capture(entry), Action::Delete) => actions::delete_capture(entry),
        (Source::Edit { source, .. }, Action::Editor) => actions::open_in_apexshot_editor(source),
        (Source::Edit { source, .. }, Action::Reveal) => actions::reveal_in_file_manager(source),
        (Source::Edit { source, kind }, Action::Delete) => {
            platform::delete_edit(*kind, &source.path);
            Ok(t("Removed the saved edit"))
        }
        (Source::Cloud(_), Action::Browser) => actions::open_in_browser(link()),
        (Source::Cloud(_), Action::CopyLink) => actions::copy_link_to_clipboard(link()),
        _ => Err(t("This upload has no link to open")),
    }
}

/// Decode `path` no larger than the preview box.
fn picture_of(path: &std::path::Path) -> Option<(Picture, (u32, u32))> {
    let image = image::open(path).ok()?;
    let dimensions = (image.width(), image.height());
    let image = if dimensions.0 > PREVIEW_WIDTH || dimensions.1 > PREVIEW_HEIGHT {
        image.thumbnail(PREVIEW_WIDTH, PREVIEW_HEIGHT)
    } else {
        image
    };
    Some((Picture::from_image(image), dimensions))
}

fn preview_of(item: &Item) -> PreviewData {
    let Some(path) = item.file() else {
        return PreviewData::default();
    };
    if !item.is_video() {
        return match picture_of(path) {
            Some((picture, dimensions)) => PreviewData {
                picture: Some(picture),
                dimensions: Some(dimensions),
                seconds: None,
            },
            None => PreviewData::default(),
        };
    }
    let meta = crate::recording::editor::ffmpeg::probe_metadata(path).ok();
    let poster = std::env::temp_dir().join(format!(
        "apexshot-history-preview-{}.png",
        std::process::id()
    ));
    let picture = crate::recording::editor::ffmpeg::extract_poster_frame(path, &poster, 0.0)
        .ok()
        .and_then(|()| picture_of(&poster))
        .map(|(picture, _)| picture);
    let _ = std::fs::remove_file(&poster);
    PreviewData {
        picture,
        dimensions: meta.as_ref().map(|meta| (meta.width, meta.height)),
        seconds: meta.map(|meta| meta.duration_seconds),
    }
}

impl Services {
    fn system() -> Self {
        Self {
            scan: scan_library,
            page: |mut pager, config| {
                let result = pager.next_page(&config).map_err(|error| error.to_string());
                (pager, result)
            },
            perform,
            thumbnail: thumbnails::submit,
            preview: preview_of,
            config: load_config,
            needs_sign_in: crate::cloud::sign_in::needs_apexshot_sign_in,
            connect: platform::connect,
            update: platform::update,
            open_url: |url| {
                if let Err(error) = crate::utils::open::open_url(url) {
                    eprintln!("[history] Could not open {url}: {error}");
                }
            },
            spawn: |job| {
                std::thread::spawn(job);
            },
        }
    }
}

/// What worker threads report back.
enum Message {
    Listed(Section, Listed),
    Page(u64, PageResult),
    Thumbnail(u64, Option<Picture>),
    Preview(String, PreviewData),
    Update(Option<Update>),
    Done {
        action: Action,
        key: String,
        result: Result<String, String>,
    },
}

#[derive(Default)]
struct Library {
    items: Vec<Item>,
    loaded: bool,
    loading: bool,
}

#[derive(Default)]
struct Cloud {
    pager: Option<UploadsPager>,
    /// Answers for an earlier listing are ignored.
    request: u64,
    loading: bool,
    more: bool,
    error: Option<String>,
    /// The token and server the listing belongs to.
    session: (String, String),
}

enum Thumb {
    Loading,
    Ready(Pixels),
    Failed,
}

struct Toast {
    title: String,
    failed: bool,
    until: f64,
}

struct State {
    services: Services,
    config: AppConfig,
    section: Section,
    libraries: [Library; 5],
    index: Option<apexshot_organizer::index::Index>,
    search: TextEdit,
    /// The items on screen, as positions in the current library.
    shown: Vec<usize>,
    /// The date headings over `shown`, with how many sit under each.
    groups: Vec<(String, usize)>,
    selected: Option<String>,
    preview: Option<Preview>,
    /// The right-click menu's top-left corner.
    menu: Option<(f32, f32)>,
    /// The item whose deletion waits for a yes.
    confirm: Option<String>,
    thumbs: HashMap<String, Thumb>,
    thumb_requests: HashMap<u64, String>,
    next_thumb: u64,
    thumb_generation: u64,
    thumb_replies: mpsc::Sender<ThumbnailReady>,
    thumb_inbox: Option<mpsc::Receiver<ThumbnailReady>>,
    cloud: Cloud,
    /// A capture to upload once the sign-in it asked for lands.
    upload_after_sign_in: Option<String>,
    toast: Option<Toast>,
    /// A newer release, offered in the corner.
    update: Option<Update>,
    /// The window's width, for moving the selection by rows.
    width: f32,
    reload_due: f64,
    clock: f64,
    sender: mpsc::Sender<Message>,
    inbox: mpsc::Receiver<Message>,
    waker: Option<Waker>,
}

fn session_of(config: &AppConfig) -> (String, String) {
    (
        config.cloud_api_token.clone(),
        resolve_cloud_backend_url(config),
    )
}

impl State {
    fn new(services: Services, section: Section) -> Self {
        let (sender, inbox) = mpsc::channel();
        let (thumb_replies, thumb_inbox) = mpsc::channel();
        Self {
            services,
            config: (services.config)().sanitized(),
            section,
            libraries: Default::default(),
            index: None,
            search: TextEdit::default(),
            shown: Vec::new(),
            groups: Vec::new(),
            selected: None,
            preview: None,
            menu: None,
            confirm: None,
            thumbs: HashMap::new(),
            thumb_requests: HashMap::new(),
            next_thumb: 0,
            thumb_generation: thumbnails::next_generation(),
            thumb_replies,
            thumb_inbox: Some(thumb_inbox),
            cloud: Cloud::default(),
            upload_after_sign_in: None,
            toast: None,
            update: None,
            width: WIDTH,
            reload_due: RELOAD_SECONDS,
            clock: 0.0,
            sender,
            inbox,
            waker: None,
        }
    }

    fn library(&self) -> &Library {
        &self.libraries[self.section as usize]
    }

    /// The item at `position` among those on screen.
    fn shown_item(&self, position: usize) -> Option<&Item> {
        self.shown
            .get(position)
            .and_then(|&index| self.library().items.get(index))
    }

    fn item(&self, key: &str) -> Option<&Item> {
        self.library().items.iter().find(|item| item.key == key)
    }

    fn selected_item(&self) -> Option<&Item> {
        self.selected.as_deref().and_then(|key| self.item(key))
    }

    /// Run `job` off the window thread; it answers through the channel.
    fn job(&self, job: impl FnOnce() -> Message + Send + 'static) {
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

    /// Scan every local library, so the sidebar can count them.
    fn start(&mut self) {
        for section in Section::ALL {
            if section != Section::Cloud {
                self.scan(section);
            }
        }
        if self.section == Section::Cloud {
            self.list_cloud();
        }
        let update = self.services.update;
        self.job(move || Message::Update(update()));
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

    /// Decode finished thumbnails off the window thread.
    fn forward_thumbnails(&mut self) {
        let Some(replies) = self.thumb_inbox.take() else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            while let Ok(ready) = replies.recv() {
                let picture = ready
                    .result
                    .ok()
                    .and_then(|path| image::open(path).ok())
                    .map(Picture::from_image);
                if sender.send(Message::Thumbnail(ready.id, picture)).is_err() {
                    break;
                }
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn scan(&mut self, section: Section) {
        let library = &mut self.libraries[section as usize];
        if std::mem::replace(&mut library.loading, true) {
            return;
        }
        let scan = self.services.scan;
        self.job(move || Message::Listed(section, scan(section)));
    }

    /// Start the Cloud listing again from its first page.
    fn list_cloud(&mut self) {
        self.cloud.request += 1;
        self.cloud.pager = None;
        self.cloud.loading = false;
        self.cloud.more = false;
        self.cloud.error = None;
        self.cloud.session = session_of(&self.config);
        self.libraries[Section::Cloud as usize] = Library::default();
        self.relayout();
        if self.cloud_listable() {
            self.cloud.pager = Some(UploadsPager::new(DEFAULT_PAGE_SIZE));
            self.next_page();
        }
    }

    fn cloud_listable(&self) -> bool {
        self.config.cloud_destination != "xbackbone" && is_cloud_logged_in(&self.config)
    }

    fn next_page(&mut self) {
        let Some(pager) = self.cloud.pager.clone() else {
            return;
        };
        if std::mem::replace(&mut self.cloud.loading, true) {
            return;
        }
        let request = self.cloud.request;
        let config = self.config.clone();
        let page = self.services.page;
        self.job(move || Message::Page(request, page(pager, config)));
    }

    /// Recompute what is on screen and the headings over it.
    fn relayout(&mut self) {
        let needle = self.search.text.trim().to_lowercase();
        // The Cloud listing comes from the server a page at a time, so it
        // cannot be searched.
        let needle = if self.section == Section::Cloud {
            String::new()
        } else {
            needle
        };
        let hits = self.text_hits(&needle);
        let items = &self.libraries[self.section as usize].items;
        self.shown = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.matches(&needle, &hits))
            .map(|(index, _)| index)
            .collect();
        self.groups = model::groups(
            self.shown.iter().map(|&index| &items[index]),
            SystemTime::now(),
        );
        if let Some(key) = &self.selected {
            if !self.shown.iter().any(|&index| items[index].key == *key) {
                self.deselect();
            }
        }
    }

    /// Screenshots whose on-screen text matches, from the organizer's index.
    fn text_hits(&self, needle: &str) -> HashSet<PathBuf> {
        let (Some(index), Section::Screenshots, false) =
            (&self.index, self.section, needle.is_empty())
        else {
            return HashSet::new();
        };
        let today = chrono::Local::now().date_naive();
        let query = apexshot_organizer::index::parse_query(needle, today);
        index
            .search(&query)
            .iter()
            .map(|hit| index.entries()[hit.entry].path.clone())
            .collect()
    }

    fn open_section(&mut self, section: Section) {
        self.section = section;
        self.menu = None;
        self.confirm = None;
        self.search.replace_text(String::new());
        self.deselect();
        self.relayout();
        if section == Section::Cloud && self.library().items.is_empty() {
            self.list_cloud();
        }
    }

    fn refresh(&mut self) {
        if self.section == Section::Cloud {
            self.list_cloud();
            return;
        }
        // Re-read the thumbnails of what is rescanned: a file may have changed.
        for item in &self.libraries[self.section as usize].items {
            self.thumbs.remove(&item.key);
        }
        self.scan(self.section);
    }

    fn select(&mut self, key: String) {
        self.menu = None;
        if self.selected.as_ref() == Some(&key) {
            return;
        }
        let Some(item) = self.item(&key).cloned() else {
            return;
        };
        self.selected = Some(key.clone());
        self.preview = None;
        if item.file().is_some() {
            let preview = self.services.preview;
            self.job(move || Message::Preview(key, preview(&item)));
        }
    }

    fn deselect(&mut self) {
        self.selected = None;
        self.preview = None;
        self.menu = None;
    }

    fn open_menu(&mut self, key: String, x: f32, y: f32) {
        self.select(key);
        self.menu = Some((x, y));
    }

    /// Ask for the thumbnail of a card that has come on screen.
    fn want_thumbnail(&mut self, key: &str) {
        if self.thumbs.contains_key(key) {
            return;
        }
        let Some(item) = self.item(key) else {
            return;
        };
        let source = match &item.source {
            model::Source::Capture(entry) => Some(ThumbnailSource::Local(entry.clone())),
            model::Source::Edit { source, .. } => Some(ThumbnailSource::Local(source.clone())),
            model::Source::Cloud(upload) => upload
                .thumbnail_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(|url| ThumbnailSource::Remote(url.to_string())),
        };
        let Some(source) = source else {
            self.thumbs.insert(key.to_string(), Thumb::Failed);
            return;
        };
        self.next_thumb += 1;
        self.thumbs.insert(key.to_string(), Thumb::Loading);
        self.thumb_requests.insert(self.next_thumb, key.to_string());
        (self.services.thumbnail)(ThumbnailRequest {
            id: self.next_thumb,
            generation: self.thumb_generation,
            source,
            reply: self.thumb_replies.clone(),
        });
    }

    fn show_toast(&mut self, title: String, failed: bool, tx: &mut Tx) {
        let seconds = if failed {
            FAILURE_SECONDS
        } else {
            NOTICE_SECONDS
        };
        self.clock = tx.clock();
        let until = self.clock + seconds;
        self.toast = Some(Toast {
            title,
            failed,
            until,
        });
        tx.wake_at(until);
    }

    /// Do `action` to the item `key`, asking first before a deletion.
    fn act(&mut self, action: Action, key: &str, tx: &mut Tx) {
        self.menu = None;
        let Some(item) = self.item(key).cloned() else {
            return;
        };
        if !item.available(action) {
            self.show_toast(t("This upload has no share link"), true, tx);
            return;
        }
        match action {
            Action::Delete => {
                self.confirm = Some(item.key);
            }
            Action::Upload if (self.services.needs_sign_in)(&(self.services.config)()) => {
                self.upload_after_sign_in = Some(item.key);
                match (self.services.connect)() {
                    Ok(()) => self.show_toast(t("Waiting for sign-in…"), false, tx),
                    Err(error) => self.show_toast(error.to_string(), true, tx),
                }
            }
            _ => self.run(action, item),
        }
    }

    fn run(&mut self, action: Action, item: Item) {
        let perform = self.services.perform;
        let key = item.key.clone();
        self.job(move || Message::Done {
            action,
            key,
            result: perform(action, &item),
        });
    }

    fn confirm_delete(&mut self) {
        let Some(key) = self.confirm.take() else {
            return;
        };
        if let Some(item) = self.item(&key).cloned() {
            self.run(Action::Delete, item);
        }
    }

    /// Drop a deleted item and move the selection to its neighbour.
    fn remove(&mut self, key: &str) {
        let position = self
            .shown
            .iter()
            .position(|&index| self.library().items[index].key == key);
        let was_selected = self.selected.as_deref() == Some(key);
        self.libraries[self.section as usize]
            .items
            .retain(|item| item.key != key);
        self.thumbs.remove(key);
        if was_selected {
            self.deselect();
        }
        self.relayout();
        if let (true, Some(position)) = (was_selected, position) {
            let next = self
                .shown_item(position.min(self.shown.len().saturating_sub(1)))
                .map(|item| item.key.clone());
            if let Some(next) = next {
                self.select(next);
            }
        }
    }

    /// Move the selection by `step` places, picking the first item when none
    /// is picked.
    fn step(&mut self, step: isize, tx: &mut Tx) {
        if self.shown.is_empty() {
            return;
        }
        let current = self.selected.as_deref().and_then(|key| {
            self.shown
                .iter()
                .position(|&index| self.library().items[index].key == key)
        });
        let next = match current {
            Some(current) => current
                .saturating_add_signed(step)
                .min(self.shown.len() - 1),
            None => 0,
        };
        let Some(key) = self.shown_item(next).map(|item| item.key.clone()) else {
            return;
        };
        self.select(key.clone());
        tx.scroll_into_view(key);
    }

    /// Keys while typing in the search field: Escape clears it, Return or Down
    /// goes to the first result.
    fn search_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Escape if !self.search.text.is_empty() => {
                self.search.replace_text(String::new());
                self.relayout();
                true
            }
            Key::Enter | Key::Down => {
                if let Some(first) = self.shown_item(0).map(|item| item.key.clone()) {
                    self.select(first.clone());
                    tx.blur();
                    tx.scroll_into_view(first);
                }
                true
            }
            _ => false,
        }
    }

    /// The window's own keys. True when one was used.
    fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.confirm.is_some() {
            match event.key {
                Key::Escape => self.confirm = None,
                Key::Enter => self.confirm_delete(),
                _ => {}
            }
            return true;
        }
        if event.is_command('f') || event.is_command('k') {
            tx.focus_when_shown("search-input", false);
            return true;
        }
        // What the search field passes up is not meant for the captures.
        if tx.text_focused() {
            return false;
        }
        let selected = self.selected.clone();
        if event.is_command('c') {
            let Some(key) = selected else {
                return false;
            };
            let action = if self.section == Section::Cloud {
                Action::CopyLink
            } else {
                Action::Copy
            };
            if self
                .item(&key)
                .is_some_and(|item| item.actions().contains(&action))
            {
                self.act(action, &key, tx);
            }
            return true;
        }
        let columns = view::columns(self.width).0 as isize;
        match event.key {
            Key::Escape => {
                if self.menu.take().is_some() {
                } else if !self.search.text.is_empty() {
                    self.search.replace_text(String::new());
                    self.relayout();
                } else if selected.is_some() {
                    self.deselect();
                } else {
                    return false;
                }
            }
            Key::Enter => {
                let Some(key) = selected else {
                    return false;
                };
                if let Some(action) = self.item(&key).map(Item::default_action) {
                    self.act(action, &key, tx);
                }
            }
            Key::Delete => {
                let Some(key) = selected else {
                    return false;
                };
                if self
                    .item(&key)
                    .is_some_and(|item| item.actions().contains(&Action::Delete))
                {
                    self.act(Action::Delete, &key, tx);
                }
            }
            Key::Left => self.step(-1, tx),
            Key::Right => self.step(1, tx),
            Key::Up => self.step(-columns, tx),
            Key::Down => self.step(columns, tx),
            _ => return false,
        }
        true
    }

    fn receive(&mut self, message: Message, tx: &mut Tx) {
        match message {
            Message::Listed(section, listed) => {
                let library = &mut self.libraries[section as usize];
                library.items = listed.items;
                library.loaded = true;
                library.loading = false;
                if section == Section::Screenshots {
                    self.index = listed.index;
                }
                if section == self.section {
                    self.relayout();
                }
            }
            Message::Page(request, (pager, result)) => {
                if request != self.cloud.request {
                    return;
                }
                self.cloud.loading = false;
                let exhausted = pager.is_exhausted();
                self.cloud.pager = Some(pager);
                let library = &mut self.libraries[Section::Cloud as usize];
                match result {
                    Ok(Some(page)) => {
                        self.cloud.more = page.has_more && !exhausted;
                        self.cloud.error = None;
                        library
                            .items
                            .extend(page.items.into_iter().map(Item::cloud));
                        library.loaded = true;
                    }
                    Ok(None) => {
                        self.cloud.more = false;
                        library.loaded = true;
                    }
                    Err(error) => {
                        // Cards already on screen stay; the failure is said.
                        if library.items.is_empty() {
                            self.cloud.error = Some(error);
                        } else {
                            self.cloud.more = true;
                            self.show_toast(error, true, tx);
                        }
                    }
                }
                if self.section == Section::Cloud {
                    self.relayout();
                }
            }
            Message::Thumbnail(id, picture) => {
                let Some(key) = self.thumb_requests.remove(&id) else {
                    return;
                };
                let thumb = match picture {
                    Some(picture) => Thumb::Ready(picture.pixels()),
                    None => Thumb::Failed,
                };
                self.thumbs.insert(key, thumb);
            }
            Message::Preview(key, data) => {
                if self.selected.as_ref() != Some(&key) {
                    return;
                }
                self.preview = Some(Preview {
                    key,
                    picture: data.picture.map(Picture::pixels),
                    dimensions: data.dimensions,
                    seconds: data.seconds,
                });
            }
            Message::Update(update) => self.update = update,
            Message::Done {
                action,
                key,
                result,
            } => match result {
                Ok(message) => {
                    if action == Action::Delete {
                        self.remove(&key);
                    }
                    self.show_toast(message, false, tx);
                }
                Err(message) => self.show_toast(message, true, tx),
            },
        }
    }

    /// Follow the settings file: theme, language, destination and account.
    fn reload(&mut self) -> bool {
        let config = (self.services.config)().sanitized();
        let changed = config.ui_theme != self.config.ui_theme
            || config.ui_language != self.config.ui_language
            || config.cloud_destination != self.config.cloud_destination
            || session_of(&config) != session_of(&self.config);
        if !changed {
            return false;
        }
        if config.ui_language != self.config.ui_language {
            crate::i18n::init(&config.ui_language);
        }
        self.config = config;
        if session_of(&self.config) != self.cloud.session && self.section == Section::Cloud {
            self.list_cloud();
        }
        true
    }

    /// One turn of the window's own work: answers from workers and due timers.
    fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.clock = now;
        let mut changed = false;
        while let Ok(message) = self.inbox.try_recv() {
            self.receive(message, tx);
            changed = true;
        }
        if self.toast.as_ref().is_some_and(|toast| now >= toast.until) {
            self.toast = None;
            changed = true;
        }
        if now >= self.reload_due {
            self.reload_due = now + RELOAD_SECONDS;
            changed |= self.reload();
            if let Some(key) = self.upload_after_sign_in.clone() {
                if !(self.services.needs_sign_in)(&self.config) {
                    self.upload_after_sign_in = None;
                    self.show_toast(
                        tfmt("Uploading {name}…", &[("name", &self.name_of(&key))]),
                        false,
                        tx,
                    );
                    if let Some(item) = self.item(&key).cloned() {
                        self.run(Action::Upload, item);
                    }
                    changed = true;
                }
            }
        }
        tx.wake_at(self.reload_due);
        changed
    }

    fn name_of(&self, key: &str) -> String {
        self.item(key)
            .map(|item| item.name.clone())
            .unwrap_or_default()
    }
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.tick(now, tx)
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    s.key(event, tx)
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((MIN_WIDTH, MIN_HEIGHT)),
        poll: Some(poll),
        on_key: Some(on_key),
        setup: Some(|s: &mut State, waker| {
            s.waker = Some(waker);
            s.forward_thumbnails();
            s.start();
        }),
        ..AppSpec::without_init(t("ApexShot History"), (WIDTH, HEIGHT), view::view)
    }
}

/// Open History, on its Cloud page when asked, and return when it closes. Like
/// the classic window it may be open more than once.
pub(super) fn run(on_cloud: bool) {
    platform::opened();
    let section = if on_cloud {
        Section::Cloud
    } else {
        Section::Screenshots
    };
    App::new(spec())
        .with_state(State::new(Services::system(), section))
        .app_id(crate::app_identity::app_id())
        .titlebar(
            Titlebar::new(view::HEADER_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
        .run();
}
