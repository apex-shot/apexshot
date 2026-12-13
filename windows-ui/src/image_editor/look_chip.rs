//! The first-run "Try a styled look" chip over the image editor canvas.
//!
//! The chip walks a short curated list of starting points for an unstyled
//! still: a wallpaper, the Frame panel's matching preset, a card shadow, and
//! where the look calls for it a 3D pose or an off-canvas bleed. The fields are
//! written into the Windows document as one undo step, the same way the
//! Background and Transform panels record their own edits.
//!
//! The chip never relies on a blind Undo to remove its look: it saves the
//! values it is about to touch (the whole background appearance, the scene
//! shadow and the stored pose) and writes them back itself. That keeps "Next
//! look" and "Undo look" atomic, so cycling never stacks two looks and removing
//! one never leaves a tilted card on the previous wallpaper.
//!
//! The wallpaper pixels are part of that snapshot. A look's wallpaper is
//! decoded and converted for painting on a worker thread before the look is
//! applied, so the pose, frame, shadow and wallpaper land in the same frame and
//! the canvas cross-fades into them; the first look starts decoding as the
//! window opens and the next one while the current one is on screen. Restoring
//! puts the saved pixels back without a decode.
//!
//! It is a local nudge only: the persisted open counter lives beside the app
//! config, and the chip disappears once Studio is unlocked or the document
//! already carries a Studio style.

use gtk4::cairo::{Format, ImageSurface};
use gtk4::prelude::*;
use gtk4::{glib, Align, Box as GtkBox, Button, Label, Orientation};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::state::background::{Appearance, Fill};
use crate::capture::editor::types::FrameStyle;
use crate::i18n::{t, tfmt};
use crate::image_editor::annotate::LookPanels;
use crate::recording::editor::model::{
    MotionSceneShadow, MotionSceneShadowPreset, DEFAULT_MOTION_END_PERSPECTIVE,
};

use super::annotate::EditorHost;
use super::ui_support::px;

/// Shortest image edge, in pixels, that gets a look. A smaller crop is mostly
/// wallpaper and frame once padded, and blown up to fill the canvas it reads
/// as a blur, so the chip stays away from it.
const MIN_LOOK_EDGE: u32 = 240;
/// Smallest fill band a look keeps, so its wallpaper is actually visible.
const LOOK_PADDING: f64 = 48.0;
/// How often the chip checks whether it should still be on screen.
const VISIBILITY_TICK: Duration = Duration::from_millis(250);
/// How often a look waiting on its wallpaper checks the decode.
const DECODE_POLL: Duration = Duration::from_millis(16);

/// A still pose that leaves the camera at rest.
const RESTING_POSE: StaticImageTransform = StaticImageTransform {
    yaw: 0.0,
    pitch: 0.0,
    roll: 0.0,
    perspective: DEFAULT_MOTION_END_PERSPECTIVE,
    pos_x: 0.0,
    pos_y: 0.0,
    zoom: 1.0,
};

/// One curated starting point. Every field maps to a control the inspector
/// panels already expose, so a look never invents a style the editor cannot
/// reproduce or edit afterwards.
struct Look {
    /// Translation key for the look's name.
    name_key: &'static str,
    /// Bundled wallpaper file name; resolved through the Background assets.
    wallpaper_file: &'static str,
    frame_style: FrameStyle,
    transform: StaticImageTransform,
    /// Fill band around the card. A larger band the user already set is kept.
    padding: f64,
    /// Corner radius to set, or `None` to keep the card's current radius (the
    /// glass presets still lift a sharp card onto their minimum).
    radius: Option<f64>,
    shadow: MotionSceneShadow,
}

/// The looks, in "Next look" order.
const LOOKS: [Look; 4] = [
    Look {
        name_key: "Frost",
        wallpaper_file: "wallpaper-001.jpg",
        frame_style: FrameStyle::GlassLight,
        transform: RESTING_POSE,
        padding: LOOK_PADDING,
        radius: None,
        shadow: MotionSceneShadow {
            preset: MotionSceneShadowPreset::None,
            opacity: 1.0,
            light: (0.65, 0.65),
        },
    },
    Look {
        name_key: "Tilt",
        wallpaper_file: "gradient-08.jpg",
        frame_style: FrameStyle::Default,
        transform: StaticImageTransform {
            yaw: -18.0,
            pitch: 10.0,
            ..RESTING_POSE
        },
        padding: 56.0,
        radius: Some(18.0),
        shadow: MotionSceneShadow {
            preset: MotionSceneShadowPreset::Hug,
            opacity: 0.9,
            light: (0.65, 0.65),
        },
    },
    Look {
        name_key: "Bleed",
        wallpaper_file: "wallpaper-021.jpg",
        frame_style: FrameStyle::Default,
        // Pushed down and right so the card runs off the canvas: the camera
        // looks up and left. The pad scales with the canvas (pos 1 moves the
        // card half a canvas), so these keep the card's top-left ~55-60% in
        // frame for both landscape and portrait stills.
        transform: StaticImageTransform {
            pos_x: -0.33,
            pos_y: -0.40,
            ..RESTING_POSE
        },
        padding: 56.0,
        radius: Some(18.0),
        shadow: MotionSceneShadow {
            preset: MotionSceneShadowPreset::None,
            opacity: 1.0,
            light: (0.65, 0.65),
        },
    },
    Look {
        name_key: "Float",
        wallpaper_file: "gradient-09.jpg",
        frame_style: FrameStyle::Default,
        transform: RESTING_POSE,
        padding: 64.0,
        radius: Some(26.0),
        shadow: MotionSceneShadow {
            preset: MotionSceneShadowPreset::Hug,
            opacity: 0.85,
            light: (0.65, 0.65),
        },
    },
];

/// The values a look overwrites, saved before it is applied so the chip can
/// put the document back exactly as it found it.
#[derive(Clone)]
struct LookSnapshot {
    background: Appearance,
    shadow: MotionSceneShadow,
    transform: StaticImageTransform,
}

/// A look's wallpaper, decoded and converted for painting.
#[derive(Clone)]
struct ReadyWallpaper {
    image: Arc<RgbaImage>,
    surface: ImageSurface,
}

type DecodedWallpaper = (RgbaImage, Vec<u8>);

enum WallpaperSlot {
    Loading(mpsc::Receiver<Option<DecodedWallpaper>>),
    Ready(ReadyWallpaper),
    Failed,
}

enum WallpaperPoll {
    Ready(ReadyWallpaper),
    Pending,
    Failed,
}

/// The looks' wallpapers, decoded ahead of time.
///
/// The full-size cache keeps only the look on screen and the one "Next look"
/// goes to: the bundled gradients are 5K images, so holding all four would
/// cost a few hundred megabytes. The thumbnail cache keeps every look, since
/// a thumbnail is a few hundred kilobytes; it is what a look shows while its
/// full wallpaper is still decoding.
struct Wallpapers {
    thumbnails: bool,
    slots: RefCell<Vec<(usize, Arc<AtomicBool>, WallpaperSlot)>>,
}

impl Wallpapers {
    fn new(thumbnails: bool) -> Self {
        Self {
            thumbnails,
            slots: RefCell::new(Vec::new()),
        }
    }

    /// Start decoding look `index`'s wallpaper unless it is already here.
    fn request(&self, index: usize) {
        let mut slots = self.slots.borrow_mut();
        if slots.iter().any(|(slot, _, _)| *slot == index) {
            return;
        }
        let path = LOOKS
            .get(index)
            .and_then(|look| look_wallpaper(look.wallpaper_file))
            .and_then(|path| {
                if self.thumbnails {
                    look_thumbnail(&path)
                } else {
                    Some(path)
                }
            });
        let cancel = Arc::new(AtomicBool::new(false));
        let slot = match path {
            Some(path) => WallpaperSlot::Loading(spawn_wallpaper_decode(
                path,
                Arc::clone(&cancel),
                !self.thumbnails,
            )),
            None => WallpaperSlot::Failed,
        };
        slots.push((index, cancel, slot));
    }

    /// Where look `index`'s wallpaper stands, finishing a decode that is done.
    fn poll(&self, index: usize) -> WallpaperPoll {
        self.request(index);
        let mut slots = self.slots.borrow_mut();
        let Some((_, _, slot)) = slots.iter_mut().find(|(slot, _, _)| *slot == index) else {
            return WallpaperPoll::Failed;
        };
        if let WallpaperSlot::Loading(receiver) = slot {
            *slot = match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return WallpaperPoll::Pending,
                Ok(Some((image, bytes))) => ready_wallpaper(image, bytes)
                    .map_or(WallpaperSlot::Failed, WallpaperSlot::Ready),
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => WallpaperSlot::Failed,
            };
        }
        match slot {
            WallpaperSlot::Ready(ready) => WallpaperPoll::Ready(ready.clone()),
            WallpaperSlot::Loading(_) => WallpaperPoll::Pending,
            WallpaperSlot::Failed => WallpaperPoll::Failed,
        }
    }

    /// Drop every wallpaper but the ones for `keep`. A dropped decode that has
    /// not started yet is skipped; one already running is discarded.
    fn retain(&self, keep: &[usize]) {
        self.slots.borrow_mut().retain(|(index, cancel, _)| {
            let kept = keep.contains(index);
            if !kept {
                cancel.store(true, Ordering::Relaxed);
            }
            kept
        });
    }
}

/// Decode a wallpaper and convert it to the painter's pixel layout on a worker
/// thread, so neither step runs on the window thread. Full-size decodes run one
/// at a time, so clicking through looks quickly never has several 5K images
/// decoding at once, and a look clicked past is skipped before it starts.
fn spawn_wallpaper_decode(
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    serial: bool,
) -> mpsc::Receiver<Option<DecodedWallpaper>> {
    static FULL_DECODE: Mutex<()> = Mutex::new(());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _turn = serial.then(|| {
            FULL_DECODE
                .lock()
                .unwrap_or_else(|error| error.into_inner())
        });
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let decoded = image::open(path).ok().map(|image| {
            let image = image.to_rgba8();
            let bytes = crate::capture::editor::render::rgba_to_cairo_argb_bytes(&image);
            (image, bytes)
        });
        if !cancel.load(Ordering::Relaxed) {
            let _ = sender.send(decoded);
        }
    });
    receiver
}

/// The bundled thumbnail for a wallpaper, if the install ships one.
fn look_thumbnail(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let thumbnail = if let Some(suffix) = name.strip_prefix("wallpaper-") {
        format!("wallpaper-thumb-{suffix}")
    } else {
        let suffix = name.strip_prefix("gradient-")?;
        format!("gradient-thumb-{suffix}")
    };
    let thumbnail = path.with_file_name(thumbnail);
    thumbnail.is_file().then_some(thumbnail)
}

/// Wrap converted pixels in a painter surface without copying them.
fn ready_wallpaper(image: RgbaImage, bytes: Vec<u8>) -> Option<ReadyWallpaper> {
    let (width, height) = (image.width(), image.height());
    let stride = Format::ARgb32.stride_for_width(width).ok()?;
    let surface = ImageSurface::create_for_data(
        bytes,
        Format::ARgb32,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
        stride,
    )
    .ok()?;
    Some(ReadyWallpaper {
        image: Arc::new(image),
        surface,
    })
}

/// What the user did with the look that was applied for them. The stored value
/// is the whole memory of the nudge: a kept look stops it, a removed one stops
/// the default and leaves the chip for a later try.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum LookDecision {
    #[default]
    Undecided,
    Kept,
    Removed,
}

/// The persisted nudge counters. They carry no identity and never leave the
/// machine; a missing or unreadable file behaves like a fresh install.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct NudgeState {
    editor_opens: u64,
    /// Opens that started with a look already applied.
    auto_offers: u64,
    decision: LookDecision,
}

fn nudges_path() -> Option<PathBuf> {
    let mut path = crate::config::config_path()?;
    path.set_file_name("studio_nudges.json");
    Some(path)
}

fn load_state(path: &Path) -> NudgeState {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &NudgeState) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let Ok(bytes) = serde_json::to_vec(state) else {
        return false;
    };
    std::fs::write(path, bytes).is_ok()
}

/// Persist one new editor-open count and return it. Counts one image editor
/// window opened with an image; a storage failure returns 0 so the nudge still
/// appears on a machine that cannot write the file.
pub(super) fn bump_editor_open() -> u64 {
    let Some(path) = nudges_path() else {
        return 0;
    };
    bump_at_path(&path)
}

fn bump_at_path(path: &Path) -> u64 {
    update_state(path, |state| {
        state.editor_opens = state.editor_opens.saturating_add(1);
    })
    .map(|state| state.editor_opens)
    .unwrap_or(0)
}

/// Count one open that started with the look applied and return the total.
fn bump_auto_offer_at_path(path: &Path) -> u64 {
    update_state(path, |state| {
        state.auto_offers = state.auto_offers.saturating_add(1);
    })
    .map(|state| state.auto_offers)
    .unwrap_or(0)
}

/// Persist what the user did with the applied look, beside the open counter.
fn record_decision(decision: LookDecision) {
    let Some(path) = nudges_path() else {
        return;
    };
    update_state(&path, |state| state.decision = decision);
}

/// Read-modify-write the nudge file under one lock. The editor path can run in
/// several threads of one process, so two near-simultaneous writes must not
/// drop each other. `None` means the file could not be written.
fn update_state(path: &Path, apply: impl FnOnce(&mut NudgeState)) -> Option<NudgeState> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());

    let mut state = load_state(path);
    apply(&mut state);
    save_state(path, &state).then_some(state)
}

pub(super) struct LookChip {
    pub(super) root: GtkBox,
    /// Run once a document has finished loading, after the window's own load
    /// work (a restored session) is done: offers the first look in that same
    /// frame, so the image first appears already styled.
    pub(super) on_document_loaded: Rc<dyn Fn()>,
}

/// Build the look chip, or `None` when this window should not show it.
///
/// The look is already on the canvas by the time the chip appears: it asks the
/// user to keep or remove what they can see, instead of offering a button that
/// describes a look they have to imagine. Every open starts with the look on
/// until the user keeps or removes one; after a removal a manual try stays
/// available until a look is kept.
pub(super) fn build(scale: f64, host: &Rc<EditorHost>) -> Option<LookChip> {
    if crate::studio_entitlement::studio_unlocked() {
        return None;
    }
    let stored = nudges_path()
        .map(|path| load_state(&path))
        .unwrap_or_default();
    if stored.decision == LookDecision::Kept {
        return None;
    }
    let auto_offer = auto_offer_due(stored);

    let chip = GtkBox::new(Orientation::Horizontal, px(2.0, scale));
    chip.add_css_class("image-editor-look-chip");
    chip.set_halign(Align::Center);
    chip.set_valign(Align::Start);
    chip.set_margin_top(px(8.0, scale));
    // The document loads asynchronously; stay hidden until one is present, so
    // the chip never flashes over an empty canvas or a styled saved session.
    chip.set_visible(false);

    let next = chip_action(&t("Next look"));
    next.set_visible(false);

    let keep = chip_action(&t("Keep"));
    keep.set_visible(false);

    let remove = chip_action(&t("Remove"));
    remove.add_css_class("image-editor-look-chip-remove");
    remove.set_visible(false);

    let action = chip_action(&t("Try a styled look"));
    action.set_tooltip_text(Some(&t("Try a styled look")));

    let dismiss = Button::new();
    dismiss.set_has_frame(false);
    dismiss.set_focusable(false);
    dismiss.add_css_class("image-editor-look-chip-dismiss");
    dismiss.set_tooltip_text(Some(&t("Hide suggestion")));
    let dismiss_label = Label::new(Some("\u{00d7}"));
    dismiss_label.add_css_class("image-editor-look-chip-dismiss-label");
    dismiss.set_child(Some(&dismiss_label));

    chip.append(&next);
    chip.append(&keep);
    chip.append(&remove);
    chip.append(&action);
    chip.append(&dismiss);

    let hidden = Rc::new(Cell::new(false));
    let hide_chip: Rc<dyn Fn()> = Rc::new({
        let chip = chip.downgrade();
        let hidden = hidden.clone();
        move || {
            hidden.set(true);
            if let Some(chip) = chip.upgrade() {
                chip.set_visible(false);
            }
        }
    });

    let look_index: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let snapshot: Rc<RefCell<Option<LookSnapshot>>> = Rc::new(RefCell::new(None));
    // The look asked for but still waiting on its decoded wallpaper.
    let pending: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));

    let show_state: Rc<dyn Fn(Option<usize>)> = {
        let action = action.clone();
        let next = next.clone();
        let keep = keep.clone();
        let remove = remove.clone();
        let dismiss = dismiss.clone();
        Rc::new(move |index| match index {
            Some(index) => {
                let upcoming = &LOOKS[next_look_index(index)];
                let name = t(upcoming.name_key);
                next.set_visible(true);
                next.set_tooltip_text(Some(&tfmt("Next look: {name}", &[("name", name.as_str())])));
                keep.set_visible(true);
                remove.set_visible(true);
                action.set_visible(false);
                dismiss.set_visible(false);
            }
            None => {
                action.set_visible(true);
                dismiss.set_visible(true);
                next.set_visible(false);
                keep.set_visible(false);
                remove.set_visible(false);
            }
        }) as Rc<dyn Fn(Option<usize>)>
    };

    // Put the document back without recording anything: a look that failed to
    // load a wallpaper is not a decision.
    let clear_look: Rc<dyn Fn()> = {
        let host = host.clone();
        let snapshot = snapshot.clone();
        let look_index = look_index.clone();
        let show_state = show_state.clone();
        Rc::new(move || {
            restore_look(&host, &snapshot);
            host.set_studio_look_remove(None);
            look_index.set(None);
            show_state(None);
        })
    };

    // The one action that drops the look, shared by the chip and the Studio
    // card, so a blocked copy or save can undo the offer and go through.
    // Keeping a look still on its thumbnail waits for the full wallpaper, so
    // the kept document never carries the small preview image.
    let keep_when_sharp = Rc::new(Cell::new(false));
    let remove_look: Rc<dyn Fn()> = {
        let clear_look = clear_look.clone();
        let hide_chip = hide_chip.clone();
        let pending = pending.clone();
        let keep_when_sharp = keep_when_sharp.clone();
        Rc::new(move || {
            pending.set(None);
            keep_when_sharp.set(false);
            clear_look();
            record_decision(LookDecision::Removed);
            crate::usage_telemetry::record_studio_look_removed();
            hide_chip();
        })
    };

    let finish_keep: Rc<dyn Fn()> = {
        let host = host.clone();
        Rc::new(move || {
            host.set_studio_look_remove(None);
            record_decision(LookDecision::Kept);
            crate::usage_telemetry::record_studio_look_kept();
        })
    };
    let keep_look: Rc<dyn Fn()> = {
        let hide_chip = hide_chip.clone();
        let pending = pending.clone();
        let look_index = look_index.clone();
        let keep_when_sharp = keep_when_sharp.clone();
        let finish_keep = finish_keep.clone();
        Rc::new(move || {
            hide_chip();
            match pending.get() {
                Some(index) if look_index.get() == Some(index) => keep_when_sharp.set(true),
                _ => {
                    pending.set(None);
                    finish_keep();
                }
            }
        })
    };

    // The first look's wallpaper decodes while the screenshot itself loads.
    let wallpapers = Rc::new(Wallpapers::new(false));
    wallpapers.request(0);
    // Every look's thumbnail is small enough to keep, so a click always has
    // something to show at once.
    let thumbnails = Rc::new(Wallpapers::new(true));
    for index in 0..LOOKS.len() {
        thumbnails.request(index);
    }
    // Whether the pending look is the one offered on open, counted only once
    // it is actually on screen.
    let pending_offer = Rc::new(Cell::new(false));
    let polling = Rc::new(Cell::new(false));

    // Put `index` on screen in one frame: the previous look comes off, the new
    // one goes on with its decoded wallpaper, and the canvas cross-fades from
    // the frame that was showing. `fade` is off for the look an opening image
    // first appears with, which has no earlier frame to fade from.
    let show_look: Rc<dyn Fn(usize, ReadyWallpaper, bool)> = {
        let host = host.clone();
        let snapshot = snapshot.clone();
        let look_index = look_index.clone();
        let show_state = show_state.clone();
        let remove_look = remove_look.clone();
        let wallpapers = wallpapers.clone();
        let pending_offer = pending_offer.clone();
        let chip = chip.downgrade();
        let hidden = hidden.clone();
        Rc::new(move |index, wallpaper, fade| {
            if fade {
                host.crossfade();
            }
            // Swap looks without going through the chip's "no look" state:
            // hiding the buttons under the pointer, even for a moment, resets
            // their click tracking and drops a quick second click.
            restore_look(&host, &snapshot);
            start_look(&host, &snapshot, index, &wallpaper);
            host.set_studio_look_remove(Some(remove_look.clone()));
            look_index.set(Some(index));
            show_state(Some(index));
            if let Some(chip) = chip.upgrade() {
                chip.set_visible(!hidden.get() && host.studio_preview_locked());
            }
            if pending_offer.replace(false) {
                crate::usage_telemetry::record_studio_look_offered();
                if let Some(path) = nudges_path() {
                    bump_auto_offer_at_path(&path);
                }
            }
            // Have the next look ready before it is asked for.
            let next = next_look_index(index);
            wallpapers.retain(&[index, next]);
            wallpapers.request(next);
        })
    };

    // Show the pending look if its wallpaper is ready. True when nothing is
    // left to wait for.
    let settle: Rc<dyn Fn(bool) -> bool> = {
        let host = host.clone();
        let wallpapers = wallpapers.clone();
        let thumbnails = thumbnails.clone();
        let pending = pending.clone();
        let pending_offer = pending_offer.clone();
        let look_index = look_index.clone();
        let keep_when_sharp = keep_when_sharp.clone();
        let finish_keep = finish_keep.clone();
        let show_look = show_look.clone();
        Rc::new(move |fade| {
            let Some(index) = pending.get() else {
                return true;
            };
            if !host.has_document() {
                return false;
            }
            let showing = look_index.get() == Some(index);
            match wallpapers.poll(index) {
                WallpaperPoll::Ready(wallpaper) => {
                    pending.set(None);
                    // Sharpening the look already on screen is the same
                    // picture: swap it in without a fade.
                    show_look(index, wallpaper, fade && !showing);
                    if keep_when_sharp.replace(false) {
                        finish_keep();
                    }
                    true
                }
                WallpaperPoll::Pending => {
                    // Show the look now on its thumbnail; the full wallpaper
                    // replaces it when the decode lands.
                    if !showing {
                        if let WallpaperPoll::Ready(thumbnail) = thumbnails.poll(index) {
                            show_look(index, thumbnail, fade);
                        }
                    }
                    false
                }
                WallpaperPoll::Failed => {
                    pending.set(None);
                    // A look already showing on its thumbnail stays as it is.
                    if !showing {
                        pending_offer.set(false);
                        host.report_error(t("Could not open background image."));
                    }
                    true
                }
            }
        })
    };

    // Ask for look `index`. It shows at once: on its full wallpaper when that
    // is decoded, otherwise on its thumbnail until the full one lands.
    let request: Rc<dyn Fn(usize)> = {
        let wallpapers = wallpapers.clone();
        let pending = pending.clone();
        let polling = polling.clone();
        let settle = settle.clone();
        Rc::new(move |index| {
            wallpapers.request(index);
            pending.set(Some(index));
            if settle(true) || polling.replace(true) {
                return;
            }
            let polling = polling.clone();
            let settle = settle.clone();
            glib::timeout_add_local(DECODE_POLL, move || {
                if settle(true) {
                    polling.set(false);
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        })
    };

    dismiss.connect_clicked({
        let hide_chip = hide_chip.clone();
        move |_| hide_chip()
    });
    keep.connect_clicked({
        let keep_look = keep_look.clone();
        move |_| keep_look()
    });
    remove.connect_clicked({
        let remove_look = remove_look.clone();
        move |_| remove_look()
    });
    next.connect_clicked({
        let request = request.clone();
        let look_index = look_index.clone();
        let pending = pending.clone();
        move |_| {
            // Clicking again before a wallpaper is ready moves on from the
            // look already asked for, not the one still on screen.
            let Some(current) = pending.get().or(look_index.get()) else {
                return;
            };
            request(next_look_index(current));
        }
    });
    action.connect_clicked({
        let request = request.clone();
        move |_| request(0)
    });

    // Decide once, when the document is in, whether it opens with the look.
    let checked = Rc::new(Cell::new(false));
    let offer: Rc<dyn Fn()> = {
        let host = host.clone();
        let chip = chip.downgrade();
        let hidden = hidden.clone();
        let checked = checked.clone();
        let pending = pending.clone();
        let pending_offer = pending_offer.clone();
        let settle = settle.clone();
        let request = request.clone();
        Rc::new(move || {
            if hidden.get() || !host.has_document() || checked.replace(true) {
                return;
            }
            let (styled, edited, small) = host
                .read(|st| {
                    let (width, height) = st.working_image.dimensions();
                    (
                        st.needs_studio_preview_mark(),
                        !st.actions.is_empty(),
                        too_small_for_a_look(width, height),
                    )
                })
                .unwrap_or((true, true, true));
            if styled || small {
                hidden.set(true);
                if let Some(chip) = chip.upgrade() {
                    chip.set_visible(false);
                }
                return;
            }
            // A reopened or annotated document is not restyled behind the
            // user's back; the manual try stays for it.
            if !auto_offer || edited {
                return;
            }
            pending_offer.set(true);
            pending.set(Some(0));
            // The wallpaper is normally decoded before the screenshot, so the
            // image's first frame already carries the look. A slow decode
            // falls back to fading the look in when it lands.
            if !settle(false) {
                request(0);
            }
        })
    };

    // Keep the chip checking that it still belongs on screen: a styled
    // document or an activated licence retires it.
    {
        let host = host.clone();
        let chip = chip.downgrade();
        let hidden = hidden.clone();
        let offer = offer.clone();
        glib::timeout_add_local(VISIBILITY_TICK, move || {
            let Some(chip) = chip.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if hidden.get() || !host.has_document() {
                chip.set_visible(false);
                return glib::ControlFlow::Continue;
            }
            // Normally done by the load listener already.
            offer();
            if !hidden.get() {
                chip.set_visible(host.studio_preview_locked());
            }
            glib::ControlFlow::Continue
        });
    }

    Some(LookChip {
        root: chip,
        on_document_loaded: offer,
    })
}

/// Whether this install starts the editor with the look on: nobody has kept
/// or removed one yet.
fn auto_offer_due(state: NudgeState) -> bool {
    state.decision == LookDecision::Undecided
}

/// Whether an image is too small to be offered a look at all.
fn too_small_for_a_look(width: u32, height: u32) -> bool {
    width.min(height) < MIN_LOOK_EDGE
}

/// One frameless text button of the chip's row.
fn chip_action(label: &str) -> Button {
    let button = Button::with_label(label);
    button.set_has_frame(false);
    button.set_focusable(false);
    button.add_css_class("image-editor-look-chip-action");
    button
}

/// The look "Next look" moves to, wrapping back to the first.
fn next_look_index(current: usize) -> usize {
    (current + 1) % LOOKS.len()
}

fn capture_snapshot(host: &Rc<EditorHost>) -> LookSnapshot {
    host.read(|st| LookSnapshot {
        background: st.background.clone(),
        shadow: st.scene_shadow.clone(),
        transform: st.static_image_transform,
    })
    .unwrap_or_else(|| LookSnapshot {
        background: Appearance::default(),
        shadow: MotionSceneShadow::default(),
        transform: StaticImageTransform::default(),
    })
}

/// Save the pre-look values, then apply `index` with its decoded wallpaper as
/// the chip's single look, in one Undo step and one repaint.
fn start_look(
    host: &Rc<EditorHost>,
    snapshot: &Rc<RefCell<Option<LookSnapshot>>>,
    index: usize,
    wallpaper: &ReadyWallpaper,
) {
    let Some(look) = LOOKS.get(index) else {
        return;
    };
    // The canvas renders a frozen pose only under the Background tool, the same
    // place the Transform and Frame controls live. Switch before opening the
    // history interaction so the tool change cannot close it early, and leave
    // the tool alone for a look that only restyles the card.
    if look.transform != RESTING_POSE {
        host.set_tool(crate::capture::editor::types::Tool::Background);
    }
    let saved = capture_snapshot(host);
    // The painter takes the already converted surface instead of building
    // one from the pixels on the next paint.
    host.set_background_source(&wallpaper.image, wallpaper.surface.clone());
    let applied = host
        .mutate(|st| {
            st.begin_history_interaction();
            apply_look_fields(&mut st.background, &mut st.scene_shadow, look);
            st.background.set_wallpaper_fill(
                Fill::Image(Arc::clone(&wallpaper.image)),
                look.wallpaper_file,
            );
            st.background.changed();
            st.set_static_image_transform(look.transform);
            st.finish_history_interaction();
        })
        .is_some();
    if applied {
        host.announce_look(LookPanels {
            transform: look.transform != saved.transform,
            style: look.frame_style != saved.background.frame_style,
            shadow: look.shadow.clamped() != saved.shadow,
        });
        *snapshot.borrow_mut() = Some(saved);
    }
}

/// Put the document back where it was before the chip applied a look.
fn restore_look(host: &Rc<EditorHost>, snapshot: &Rc<RefCell<Option<LookSnapshot>>>) {
    let Some(saved) = snapshot.borrow_mut().take() else {
        return;
    };
    // Drop the wallpaper this look may still be decoding, then remove the
    // step the look recorded and write the saved values back without adding
    // one of its own.
    host.cancel_background_load();
    host.mutate(|st| {
        st.discard_last_history_step_if_current();
        st.restore_look_snapshot(
            saved.background.clone(),
            saved.shadow.clone(),
            saved.transform,
        );
    });
}

/// Write one look's appearance fields. The transform is stored separately; the
/// caller applies it through [`EditorState::set_static_image_transform`].
fn apply_look_fields(background: &mut Appearance, shadow: &mut MotionSceneShadow, look: &Look) {
    background.set_padding(background.padding.max(look.padding));
    background.frame_style = look.frame_style;
    if let Some(radius) = look.radius {
        background.radius = radius;
    }
    // Glass needs corners to catch the light: lift a sharp card onto the glass
    // minimum the Frame panel uses, but leave a radius the user already set.
    if look.frame_style.spec().liquid && background.radius < 12.0 {
        background.radius = 20.0;
    }
    background.changed();
    *shadow = look.shadow.clamped();
}

/// Resolve a look's wallpaper, falling back to the first bundled wallpaper when
/// an install ships without the chosen one.
fn look_wallpaper(file_name: &str) -> Option<PathBuf> {
    let directory = crate::video_editor::background::asset_directory()?;
    let chosen = directory.join(file_name);
    if chosen.is_file() {
        return Some(chosen);
    }
    let fallback = directory.join("wallpaper-001.jpg");
    fallback.is_file().then_some(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::state::background::Fill;
    use crate::capture::editor::state::EditorState;
    use image::{Rgba, RgbaImage};
    use std::sync::Arc;

    fn scratch_path(case: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "apexshot-windows-look-nudges-{}-{case}",
                std::process::id()
            ))
            .join("studio_nudges.json")
    }

    #[test]
    fn the_chip_offers_four_looks_over_four_wallpapers() {
        assert_eq!(LOOKS.len(), 4);
        let mut wallpapers: Vec<&str> = LOOKS.iter().map(|look| look.wallpaper_file).collect();
        wallpapers.sort_unstable();
        wallpapers.dedup();
        assert_eq!(wallpapers.len(), LOOKS.len(), "one wallpaper per look");
        assert_eq!(
            LOOKS
                .iter()
                .map(|look| look.wallpaper_file)
                .collect::<Vec<_>>(),
            vec![
                "wallpaper-001.jpg",
                "gradient-08.jpg",
                "wallpaper-021.jpg",
                "gradient-09.jpg",
            ]
        );
    }

    #[test]
    fn the_tilt_look_carries_a_3d_pose_and_stays_centred() {
        let tilt = LOOKS
            .iter()
            .find(|look| look.name_key == "Tilt")
            .expect("a tilt look");
        assert!(tilt.transform.yaw.abs() > 1.0);
        assert!(tilt.transform.pitch.abs() > 1.0);
        assert_eq!(tilt.transform.roll, 0.0);
        assert_eq!(tilt.transform.pos_x, 0.0);
        assert_eq!(tilt.transform.pos_y, 0.0);
        assert_eq!(tilt.shadow.preset, MotionSceneShadowPreset::Hug);
        assert!((tilt.shadow.opacity - 0.9).abs() < 1e-9);
    }

    #[test]
    fn the_bleed_look_runs_off_the_lower_right_edge() {
        let bleed = LOOKS
            .iter()
            .find(|look| look.name_key == "Bleed")
            .expect("a bleed look");
        // The Position pad is camera framing: negative X/Y push the card down
        // and right, out of the frame, leaving its top-left corner visible.
        assert!(bleed.transform.pos_x < 0.0);
        assert!(bleed.transform.pos_y < 0.0);
        assert_eq!(bleed.transform.yaw, 0.0);
        assert_eq!(bleed.transform.pitch, 0.0);
        assert_eq!(bleed.frame_style, FrameStyle::Default);
        assert_eq!(bleed.radius, Some(18.0));
        assert_eq!(bleed.shadow.preset, MotionSceneShadowPreset::None);
    }

    #[test]
    fn next_look_wraps_from_the_last_look_to_the_first() {
        assert_eq!(next_look_index(0), 1);
        for index in 1..LOOKS.len() - 1 {
            assert_eq!(next_look_index(index), index + 1);
        }
        assert_eq!(next_look_index(LOOKS.len() - 1), 0);
    }

    #[test]
    fn a_snapshot_restores_every_field_a_look_touches() {
        let mut styled = Appearance::default();
        styled.fill = Fill::Image(Arc::new(RgbaImage::from_pixel(1, 1, Rgba([7, 9, 11, 255]))));
        styled.padding = 20.0;
        styled.radius = 12.0;
        styled.frame_style = FrameStyle::Border;
        let original = LookSnapshot {
            background: styled,
            shadow: MotionSceneShadow {
                preset: MotionSceneShadowPreset::Hug,
                opacity: 0.5,
                light: (0.2, -0.4),
            },
            transform: StaticImageTransform {
                yaw: 6.0,
                pos_x: 0.2,
                ..RESTING_POSE
            },
        };
        let mut background = original.background.clone();
        let mut shadow = original.shadow.clone();
        // Two looks in a row: the second replaces the first, and the snapshot
        // must still undo both.
        apply_look_fields(&mut background, &mut shadow, &LOOKS[1]);
        apply_look_fields(&mut background, &mut shadow, &LOOKS[2]);
        assert_ne!(background.padding, original.background.padding);
        assert_ne!(background.frame_style, original.background.frame_style);
        assert_ne!(shadow, original.shadow);

        // The snapshot is written back exactly, pose included.
        let mut state = EditorState::new(RgbaImage::new(40, 30));
        state.background = background;
        state.scene_shadow = shadow;
        state.static_image_transform = StaticImageTransform {
            yaw: -8.0,
            ..RESTING_POSE
        };
        state.restore_look_snapshot(
            original.background.clone(),
            original.shadow.clone(),
            original.transform,
        );
        assert_eq!(state.background.padding, original.background.padding);
        assert_eq!(state.background.radius, original.background.radius);
        assert_eq!(
            state.background.frame_style,
            original.background.frame_style
        );
        assert!(matches!(&state.background.fill, Fill::Image(_)));
        assert_eq!(state.scene_shadow, original.shadow);
        assert_eq!(state.static_image_transform, original.transform);
    }

    #[test]
    fn every_look_sets_a_frame_shadow_and_pose_explicitly() {
        for look in &LOOKS {
            let mut background = Appearance::default();
            let mut shadow = MotionSceneShadow::default();
            apply_look_fields(&mut background, &mut shadow, look);
            assert!(background.padding >= LOOK_PADDING);
            assert_eq!(background.frame_style, look.frame_style);
            assert_eq!(shadow, look.shadow);
            if let Some(radius) = look.radius {
                assert_eq!(background.radius, radius);
            }
        }
        // Glass keeps a radius the user already set but lifts a sharp card.
        let frost = LOOKS
            .iter()
            .find(|look| look.name_key == "Frost")
            .expect("a frost look");
        let mut background = Appearance::default();
        let mut shadow = MotionSceneShadow::default();
        apply_look_fields(&mut background, &mut shadow, frost);
        assert_eq!(background.radius, 20.0);
        background.radius = 16.0;
        apply_look_fields(&mut background, &mut shadow, frost);
        assert_eq!(background.radius, 16.0);
    }

    #[test]
    fn a_decision_stops_the_default_look_for_good() {
        let path = scratch_path("decision");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert!(auto_offer_due(load_state(&path)), "a fresh install offers");

        // Removing drops the default but leaves a manual try for later.
        update_state(&path, |state| state.decision = LookDecision::Removed);
        let removed = load_state(&path);
        assert_eq!(removed.decision, LookDecision::Removed);
        assert!(!auto_offer_due(removed));

        // Keeping it is a decision too: no further nudging at all.
        update_state(&path, |state| state.decision = LookDecision::Kept);
        assert_eq!(load_state(&path).decision, LookDecision::Kept);

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn every_open_offers_the_look_until_one_is_decided() {
        let path = scratch_path("offers");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        for expected in 1..=20 {
            assert_eq!(bump_auto_offer_at_path(&path), expected);
            assert!(auto_offer_due(load_state(&path)), "open {expected} offers");
        }

        // The counter saturates instead of wrapping.
        update_state(&path, |state| state.auto_offers = u64::MAX);
        assert!(auto_offer_due(load_state(&path)));
        assert_eq!(bump_auto_offer_at_path(&path), u64::MAX);

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn small_images_get_no_look() {
        assert!(too_small_for_a_look(105, 47));
        assert!(too_small_for_a_look(1920, 200));
        assert!(!too_small_for_a_look(240, 240));
        assert!(!too_small_for_a_look(1907, 1032));
    }

    #[test]
    fn the_open_counter_persists_and_survives_a_corrupt_file() {
        let path = scratch_path("counter");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert_eq!(load_state(&path).editor_opens, 0);
        assert_eq!(bump_at_path(&path), 1);
        assert_eq!(bump_at_path(&path), 2);
        assert_eq!(load_state(&path).editor_opens, 2);

        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(bump_at_path(&path), 1);

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
