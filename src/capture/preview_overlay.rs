use crate::capture_overlay::CaptureDisplay;
use crate::config::load_config;
use crate::i18n::t;
use gdk4x11::{X11Display, X11Surface};
use gtk4::gdk::Key;
use gtk4::gio::prelude::ApplicationExtManual;
use gtk4::{
    gdk,
    glib::{self, ControlFlow},
    prelude::*,
    Align, ApplicationWindow, Box as GtkBox, Button, CssProvider, DragSource, DrawingArea,
    DropTargetAsync, EventControllerKey, FileChooserNative, Label, Orientation, Overlay,
    ProgressBar, WidgetPaintable, Window,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, Once,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The explicit upload's lifecycle. Every terminal state returns to `Idle`
/// after the card has shown its result.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
enum PreviewUploadPhase {
    Idle,
    Uploading,
    Done,
    Failed,
}

/// The upload child the card supervises, so cancellation can kill it.
struct PreviewUploadSupervisor {
    generation: u64,
    child: Rc<RefCell<Option<std::process::Child>>>,
}

/// The accepted upload a delivery failure can retry. It is present only while
/// the card waits for a safe delivery and is cleared by settle or close.
#[derive(Clone)]
struct PendingDelivery {
    url: String,
    heads_up: Option<crate::cloud::limit_prompt::UploadHeadsUp>,
}

/// What the delivery worker managed to do. Either path is enough to keep the
/// link recoverable; when both fail the card must stay and offer a retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeliveryOutcome {
    copied: bool,
    notified: bool,
}

impl DeliveryOutcome {
    fn safe(self) -> bool {
        self.copied || self.notified
    }
}

/// One card's upload state, shared by its button, poll, keyboard and close
/// paths. The generation makes a late line from a cancelled or replaced child
/// harmless.
#[derive(Clone)]
struct PreviewUploadState {
    phase: Rc<Cell<PreviewUploadPhase>>,
    generation: Rc<Cell<u64>>,
    supervisor: Rc<RefCell<Option<PreviewUploadSupervisor>>>,
    /// Whether the daemon currently sees this card as busy. Clearing it is
    /// idempotent, so every close path can call it.
    signal_raised: Rc<Cell<bool>>,
    /// The accepted upload while a delivery failure is retryable.
    delivery: Rc<RefCell<Option<PendingDelivery>>>,
    /// True while a background delivery attempt is in flight.
    delivering: Rc<Cell<bool>>,
}

impl PreviewUploadState {
    fn new() -> Self {
        Self {
            phase: Rc::new(Cell::new(PreviewUploadPhase::Idle)),
            generation: Rc::new(Cell::new(0)),
            supervisor: Rc::new(RefCell::new(None)),
            signal_raised: Rc::new(Cell::new(false)),
            delivery: Rc::new(RefCell::new(None)),
            delivering: Rc::new(Cell::new(false)),
        }
    }

    /// Tell the daemon whether the card is busy. The card stays marked busy
    /// through its brief result so the stack never pulls it away mid-upload.
    fn signal(&self, busy: bool) {
        if self.signal_raised.get() == busy {
            return;
        }
        self.signal_raised.set(busy);
        report_card_state(crate::preview_launch::PREVIEW_UPLOADING_SIGNAL, busy);
    }

    fn is_idle(&self) -> bool {
        self.phase.get() == PreviewUploadPhase::Idle
    }

    /// Claim the card for an upload, or `None` while one is already active.
    fn begin(&self) -> Option<u64> {
        if !self.is_idle() {
            return None;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.delivery.borrow_mut().take();
        self.delivering.set(false);
        self.phase.set(PreviewUploadPhase::Uploading);
        Some(generation)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.get() == generation
    }

    fn transition(&self, generation: u64, phase: PreviewUploadPhase) -> bool {
        if !self.is_current(generation) || self.phase.get() != PreviewUploadPhase::Uploading {
            return false;
        }
        self.phase.set(phase);
        true
    }

    /// Show the result for a moment, then hand the ordinary controls back.
    fn settle(&self, generation: u64) -> bool {
        if !self.is_current(generation) || self.is_idle() {
            return false;
        }
        self.delivery.borrow_mut().take();
        self.delivering.set(false);
        self.phase.set(PreviewUploadPhase::Idle);
        true
    }

    fn supervise(&self, generation: u64, child: Rc<RefCell<Option<std::process::Child>>>) {
        *self.supervisor.borrow_mut() = Some(PreviewUploadSupervisor { generation, child });
    }

    /// Abort the request by killing its process. Returns false when nothing was
    /// in flight, so a closing card after success leaves the child alone.
    fn cancel(&self) -> bool {
        if self.phase.get() != PreviewUploadPhase::Uploading {
            return false;
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.delivery.borrow_mut().take();
        self.delivering.set(false);
        self.phase.set(PreviewUploadPhase::Idle);
        self.signal(false);
        self.kill_child();
        true
    }

    fn kill_child(&self) {
        if let Some(supervisor) = self.supervisor.borrow_mut().take() {
            if let Some(mut child) = supervisor.child.borrow_mut().take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Whether `generation` still owns the card and is in `phase`. Every queued
/// event gets this check before it may touch the UI, the clipboard or a prompt.
fn preview_upload_event_is_live(
    state: &PreviewUploadState,
    generation: u64,
    phase: PreviewUploadPhase,
) -> bool {
    state.is_current(generation) && state.phase.get() == phase
}

/// Take an upload out of service when the window closes. Unlike the Cancel
/// button this also kills a child that is past `Uploading`, and it invalidates
/// an in-flight copy through the generation.
fn shutdown_preview_upload(state: &PreviewUploadState) {
    state.generation.set(state.generation.get().wrapping_add(1));
    state.delivery.borrow_mut().take();
    state.delivering.set(false);
    state.phase.set(PreviewUploadPhase::Idle);
    state.signal(false);
    state.kill_child();
}

/// The dimmed surface the card shows over its screenshot while uploading.
/// It follows the Windows result card: a centered status, a thin bar along the
/// bottom beside a round X, then a check or X glyph over the result.
#[derive(Clone)]
struct PreviewUploadUi {
    card: Overlay,
    dim: Overlay,
    uploading: GtkBox,
    terminal: GtkBox,
    glyph: gtk4::Image,
    title: Label,
    status: Label,
    bar: ProgressBar,
    cancel: Button,
    retry: Button,
    close: Button,
    actions: GtkBox,
    upload: Button,
    controls: Rc<Vec<Button>>,
}

impl PreviewUploadUi {
    /// Keep the dim above hints that were added after it was constructed.
    fn raise(&self) {
        if self.dim.parent().is_some() {
            self.card.remove_overlay(&self.dim);
        }
        self.card.add_overlay(&self.dim);
        self.card.set_measure_overlay(&self.dim, false);
    }

    fn show_uploading(&self) {
        self.raise();
        self.uploading.set_visible(true);
        self.terminal.set_visible(false);
        self.title.set_text(&t("Uploading…"));
        self.glyph.set_visible(false);
        self.bar.set_fraction(0.0);
        self.bar.set_visible(true);
        self.cancel.set_visible(true);
        self.actions.set_visible(false);
        self.dim.set_visible(true);
        self.upload.set_sensitive(false);
        for control in self.controls.iter() {
            control.set_visible(false);
        }
    }

    fn show_progress(&self, sent: u64, total: u64) {
        self.bar.set_fraction(preview_upload_fraction(sent, total));
    }

    /// The upload was accepted; `link_copied` reports whether the delivery
    /// worker has already put the share link on the clipboard. The link itself
    /// travels in the notification, and the card never claims a copy that has
    /// not happened.
    fn show_upload_complete(&self, link_copied: bool) {
        self.raise();
        self.uploading.set_visible(false);
        self.terminal.set_visible(true);
        self.glyph.set_icon_name(Some(
            crate::capture::editor::window::icon_names::custom::CHECK_SYMBOLIC,
        ));
        self.glyph.set_visible(true);
        self.status.set_text(&if link_copied {
            t("Link copied")
        } else {
            t("Upload complete")
        });
        self.status.set_visible(true);
        self.bar.set_visible(false);
        self.cancel.set_visible(false);
        self.actions.set_visible(false);
        self.dim.set_visible(true);
    }

    /// The verified copy failed, so the check becomes an X. The link and the
    /// delivery outcome stay off the card.
    fn show_copy_failed(&self) {
        self.raise();
        self.uploading.set_visible(false);
        self.terminal.set_visible(true);
        self.glyph.set_icon_name(Some(
            crate::capture::editor::window::icon_names::DISMISS_REGULAR,
        ));
        self.glyph.set_visible(true);
        self.status.set_text(&t("Copy failed"));
        self.status.set_visible(true);
        self.bar.set_visible(false);
        self.cancel.set_visible(false);
        self.actions.set_visible(false);
        self.dim.set_visible(true);
    }

    /// Both the clipboard and the notification failed. Keep one generic
    /// status and two accessible actions: retry the delivery, or close.
    fn show_delivery_failed(&self) {
        self.show_copy_failed();
        self.actions.set_visible(true);
        self.retry.set_sensitive(true);
        self.close.set_visible(true);
    }

    /// A delivery retry is running in the background. Keep the close action so
    /// the user is never trapped; the retry waits for the outcome.
    fn show_delivering(&self) {
        self.show_copy_failed();
        self.actions.set_visible(true);
        self.retry.set_sensitive(false);
        self.close.set_visible(true);
    }

    fn show_failure(&self) {
        self.raise();
        self.uploading.set_visible(false);
        self.terminal.set_visible(true);
        self.glyph.set_icon_name(Some(
            crate::capture::editor::window::icon_names::DISMISS_REGULAR,
        ));
        self.glyph.set_visible(true);
        self.status.set_text(&t("Upload failed"));
        self.status.set_visible(true);
        self.bar.set_visible(false);
        self.cancel.set_visible(false);
        self.actions.set_visible(false);
        self.dim.set_visible(true);
    }

    fn restore(&self) {
        self.dim.set_visible(false);
        self.uploading.set_visible(true);
        self.terminal.set_visible(false);
        self.bar.set_visible(false);
        self.cancel.set_visible(false);
        self.actions.set_visible(false);
        self.glyph.set_visible(false);
        self.title.set_text(&t("Uploading…"));
        self.upload.set_sensitive(true);
        for control in self.controls.iter() {
            control.set_visible(true);
        }
    }
}

/// The share of the body already sent, clamped for the progress bar.
fn preview_upload_fraction(sent: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    (sent as f64 / total as f64).clamp(0.0, 1.0)
}

fn cancel_preview_upload(state: &PreviewUploadState, ui: &PreviewUploadUi) {
    if !state.cancel() {
        return;
    }
    ui.restore();
}

fn fail_preview_upload(state: &PreviewUploadState, ui: &PreviewUploadUi, message: &str) {
    let generation = state.generation.get();
    if !state.transition(generation, PreviewUploadPhase::Failed) {
        return;
    }
    state.signal(false);
    ui.show_failure();
    // The card only says the upload failed; the reason goes to the
    // notification with the rest of the detail.
    let reason = message.to_string();
    std::thread::spawn(move || {
        crate::utils::notify::desktop_notification_replace(0, &t("Upload failed"), &reason);
    });
    finish_preview_upload(
        state,
        ui,
        generation,
        PREVIEW_UPLOAD_FAILURE_MS,
        None,
        PreviewDismissAction::Close,
    );
}

fn finish_preview_upload(
    state: &PreviewUploadState,
    ui: &PreviewUploadUi,
    generation: u64,
    delay_ms: u64,
    dismiss: Option<glib::WeakRef<Window>>,
    action: PreviewDismissAction,
) {
    let state = state.clone();
    let ui = ui.clone();
    glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
        if !state.settle(generation) {
            return;
        }
        state.signal(false);
        ui.restore();
        if let Some(window) = dismiss.and_then(|window| window.upgrade()) {
            dismiss_preview_window(&window, action);
        }
    });
}

/// Run the clipboard copy, the one result notification and any retry on a
/// worker. The GTK thread only receives the typed outcome; it never waits on
/// the clipboard helper or the notification transport.
///
/// The copy starts after `done` was accepted as current, so a cancelled or
/// stale result cannot overwrite the clipboard. The notification goes through
/// the daemon when it asked to carry it, because the card closes after a
/// successful upload and the notification would close with it. When neither
/// delivery path succeeds the card stays with a generic status and accessible
/// retry/close actions; it is never auto-closed over an undelivered link.
fn start_preview_upload_delivery(
    url: String,
    heads_up: Option<crate::cloud::limit_prompt::UploadHeadsUp>,
    retrying: bool,
    state: PreviewUploadState,
    ui: PreviewUploadUi,
    window: glib::WeakRef<Window>,
    action: PreviewDismissAction,
) {
    let generation = state.generation.get();
    if state.phase.get() != PreviewUploadPhase::Done
        || !state.is_current(generation)
        || state.delivering.replace(true)
    {
        return;
    }
    *state.delivery.borrow_mut() = Some(PendingDelivery {
        url: url.clone(),
        heads_up: heads_up.clone(),
    });
    if retrying {
        ui.show_delivering();
    }
    let (sender, receiver) = std::sync::mpsc::channel::<DeliveryOutcome>();
    std::thread::spawn(move || {
        let copied = crate::utils::clipboard::copy_text_via_persistent_helper(&url).is_ok();
        let notified =
            crate::cloud::copy_link_notice::relay_result_to_daemon(&url, heads_up.as_ref(), copied)
                || crate::cloud::copy_link_notice::notify_result(&url, heads_up.as_ref(), copied);
        let _ = sender.send(DeliveryOutcome { copied, notified });
    });
    glib::timeout_add_local(Duration::from_millis(50), move || {
        if window.upgrade().is_none() {
            state.delivering.set(false);
            return ControlFlow::Break;
        }
        let outcome = match receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                state.delivering.set(false);
                if preview_upload_event_is_live(&state, generation, PreviewUploadPhase::Done) {
                    ui.show_copy_failed();
                    ui.show_delivery_failed();
                }
                return ControlFlow::Break;
            }
        };
        state.delivering.set(false);
        if !preview_upload_event_is_live(&state, generation, PreviewUploadPhase::Done) {
            return ControlFlow::Break;
        }
        if outcome.copied {
            ui.show_upload_complete(true);
        } else {
            ui.show_copy_failed();
        }
        if !outcome.safe() {
            // Both the clipboard and the notification failed: keep the card,
            // the retry action and the busy signal until a delivery succeeds
            // or the user explicitly closes. Never auto-close here.
            ui.show_delivery_failed();
            return ControlFlow::Break;
        }
        *state.delivery.borrow_mut() = None;
        // Live Settings value, so the toggle applies without reopening the
        // card.
        let close_after = load_config().sanitized().quick_access_close_after_uploading;
        let dismiss = should_close_preview_after_upload(close_after).then(|| window.clone());
        finish_preview_upload(
            &state,
            &ui,
            generation,
            PREVIEW_UPLOAD_SUCCESS_MS,
            dismiss,
            action,
        );
        ControlFlow::Break
    });
}

/// True when `focus` is one of the dim's visible buttons, so the card must let
/// Return/Space reach it instead of swallowing them.
fn upload_action_focused(ui: &PreviewUploadUi, focus: Option<&gtk4::Widget>) -> bool {
    let Some(focus) = focus else {
        return false;
    };
    [&ui.cancel, &ui.retry, &ui.close]
        .into_iter()
        .any(|button| button.is_visible() && button.upcast_ref::<gtk4::Widget>() == focus)
}

fn focused_upload_action(window: &Window, ui: &PreviewUploadUi) -> bool {
    upload_action_focused(ui, gtk4::prelude::GtkWindowExt::focus(window).as_ref())
}

fn poll_preview_upload(
    receiver: std::sync::mpsc::Receiver<(u64, crate::cloud::upload_helper::UploadEvent)>,
    child: Rc<RefCell<Option<std::process::Child>>>,
    state: PreviewUploadState,
    ui: PreviewUploadUi,
    window: glib::WeakRef<Window>,
    action: PreviewDismissAction,
    generation: u64,
) {
    glib::timeout_add_local(Duration::from_millis(50), move || {
        if window.upgrade().is_none() {
            return ControlFlow::Break;
        }
        loop {
            match receiver.try_recv() {
                Ok((event_generation, event)) => {
                    // A cancelled upload's queued lines must not reach a newer
                    // upload: both the poll's generation and the card's current
                    // generation have to agree before any side effect.
                    if event_generation != generation || !state.is_current(generation) {
                        continue;
                    }
                    match event {
                        crate::cloud::upload_helper::UploadEvent::Progress { sent, total } => {
                            if preview_upload_event_is_live(
                                &state,
                                generation,
                                PreviewUploadPhase::Uploading,
                            ) {
                                ui.show_progress(sent, total);
                            }
                        }
                        crate::cloud::upload_helper::UploadEvent::Done { url, heads_up } => {
                            if !state.transition(generation, PreviewUploadPhase::Done) {
                                continue;
                            }
                            ui.show_upload_complete(false);
                            start_preview_upload_delivery(
                                url,
                                heads_up,
                                false,
                                state.clone(),
                                ui.clone(),
                                window.clone(),
                                action,
                            );
                        }
                        crate::cloud::upload_helper::UploadEvent::Failed { error, limit } => {
                            if !state.transition(generation, PreviewUploadPhase::Failed) {
                                continue;
                            }
                            state.signal(false);
                            ui.show_failure();
                            match limit.as_ref() {
                                Some(limit) => {
                                    // A hard limit keeps its structured upgrade
                                    // prompt; the notification states it too.
                                    let headline = crate::cloud::upgrade::headline(limit);
                                    std::thread::spawn(move || {
                                        crate::utils::notify::desktop_notification_replace(
                                            0,
                                            &t("Not uploaded"),
                                            &headline,
                                        );
                                    });
                                    if let Some(window) = window.upgrade() {
                                        crate::cloud::upgrade::show_prompt(&window, limit);
                                    }
                                }
                                None => {
                                    std::thread::spawn(move || {
                                        crate::utils::notify::desktop_notification_replace(
                                            0,
                                            &t("Upload failed"),
                                            &error,
                                        );
                                    });
                                }
                            }
                            finish_preview_upload(
                                &state,
                                &ui,
                                generation,
                                PREVIEW_UPLOAD_FAILURE_MS,
                                None,
                                action,
                            );
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(mut child) = child.borrow_mut().take() {
                        let _ = child.wait();
                    }
                    let current = state
                        .supervisor
                        .borrow()
                        .as_ref()
                        .is_some_and(|supervisor| supervisor.generation == generation);
                    if current {
                        state.supervisor.borrow_mut().take();
                    }
                    if state.is_current(generation) {
                        fail_preview_upload(
                            &state,
                            &ui,
                            &t("ApexShot lost contact with the upload worker."),
                        );
                    }
                    return ControlFlow::Break;
                }
            }
        }
        ControlFlow::Continue
    });
}

const PREVIEW_TIMING_ENV: &str = "APEXSHOT_PREVIEW_TIMING";
const PREVIEW_PARENT_START_ENV: &str = "APEXSHOT_PREVIEW_PARENT_START_MS";
const PREVIEW_DISABLE_LAYER_SHELL_ENV: &str = "APEXSHOT_PREVIEW_DISABLE_LAYER_SHELL";

#[derive(Clone)]
struct PreviewStartupProbe {
    enabled: bool,
    startup: Instant,
    path: PathBuf,
    parent_start_ms: Option<u128>,
}

impl PreviewStartupProbe {
    fn from_env(path: PathBuf) -> Self {
        let enabled = std::env::var_os(PREVIEW_TIMING_ENV).is_some();
        let parent_start_ms = std::env::var(PREVIEW_PARENT_START_ENV)
            .ok()
            .and_then(|value| value.parse::<u128>().ok());

        Self {
            enabled,
            startup: Instant::now(),
            path,
            parent_start_ms,
        }
    }

    fn log(&self, stage: &str) {
        if !self.enabled {
            return;
        }

        let local_ms = self.startup.elapsed().as_millis();
        if let (Some(parent_start_ms), Ok(now)) = (
            self.parent_start_ms,
            SystemTime::now().duration_since(UNIX_EPOCH),
        ) {
            let total_ms = now.as_millis().saturating_sub(parent_start_ms);
            eprintln!(
                "[preview-timing] {} local={}ms total={}ms path={}",
                stage,
                local_ms,
                total_ms,
                self.path.display()
            );
        } else {
            eprintln!(
                "[preview-timing] {} local={}ms path={}",
                stage,
                local_ms,
                self.path.display()
            );
        }
    }
}

use thiserror::Error;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::wrapper::ConnectionExt;
use x11rb::{
    connection::Connection,
    protocol::xproto::{self, ClipOrdering, ConnectionExt as _},
};

/// Generate a unique preview ID based on PID and current timestamp (milliseconds).
fn generate_preview_id(pid: u32) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("preview-{}-{}", pid, ts)
}

/// Whether the daemon is going to send this card the capture's final path.
fn preview_renames_enabled() -> bool {
    std::env::var(crate::preview_launch::PREVIEW_RENAMES_ENV)
        .map(|value| value == "1")
        .unwrap_or(false)
}

/// The after-capture copy this card should make itself, when the daemon asks
/// for one because the card holds the focus the compositor needs.
fn preview_card_copy() -> Option<crate::utils::clipboard::CardCopy> {
    std::env::var(crate::preview_launch::PREVIEW_COPY_ENV)
        .ok()
        .and_then(|value| crate::utils::clipboard::CardCopy::from_env_value(&value))
}

/// Parse one line the daemon writes to the preview's stdin.
///
/// A message is `path<TAB><new path>` for a final name, or
/// `path-interim<TAB><new path>` when the rule-based name is in place but a
/// background refine may still rename the file. The flag says which. Anything
/// else is ignored, and an empty path is not a location.
fn parse_preview_message(line: &str) -> Option<(PathBuf, bool)> {
    let line = line.trim_end_matches(['\n', '\r']);
    for (prefix, is_final) in [("path-interim\t", false), ("path\t", true)] {
        let Some(path) = line.strip_prefix(prefix) else {
            continue;
        };
        if path.is_empty() {
            return None;
        }
        return Some((PathBuf::from(path), is_final));
    }
    None
}

/// One line the daemon writes to a card.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PreviewInput {
    Path { path: PathBuf, is_final: bool },
    Slot(usize),
    Suspend,
    Resume,
    Dismiss,
}

/// `upload-notice\t0|1`: the daemon's answer to this card's result relay, true
/// when its `Notify` call was accepted.
fn parse_upload_notice_reply(line: &str) -> Option<bool> {
    let line = line.trim_end_matches(['\n', '\r']);
    let value = line
        .strip_prefix(crate::preview_launch::PREVIEW_CARD_UPLOAD_NOTICE_RESULT)?
        .strip_prefix('\t')?;
    match value.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// Parse any daemon message. Path lines keep their existing shape; the
/// stack and lifecycle messages are plain words.
fn parse_preview_input(line: &str) -> Option<PreviewInput> {
    let line = line.trim_end_matches(['\n', '\r']);
    if let Some((path, is_final)) = parse_preview_message(line) {
        return Some(PreviewInput::Path { path, is_final });
    }
    if let Some(slot) = line.strip_prefix("slot\t") {
        return slot.trim().parse().ok().map(PreviewInput::Slot);
    }
    match line {
        "suspend" => Some(PreviewInput::Suspend),
        "resume" => Some(PreviewInput::Resume),
        "dismiss" => Some(PreviewInput::Dismiss),
        _ => None,
    }
}

/// Report one piece of card state to the daemon on stdout. Lines stay quiet
/// when the card was started from a terminal instead of the daemon.
fn report_card_state(name: &str, value: bool) {
    if std::io::stdout().is_terminal() {
        return;
    }
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{name}\t{}", u8::from(value));
    let _ = stdout.flush();
}

/// Tell the daemon how many cards fit on this card's display. The daemon
/// trims a stack it could not measure itself. A compact card overrides the
/// count because it cannot share the screen with another card.
fn report_card_room(
    target_display: Option<CaptureDisplay>,
    slot_height: i32,
    room_override: Option<usize>,
) {
    if std::io::stdout().is_terminal() {
        return;
    }
    let room = room_override.or_else(|| {
        let height = target_display
            .map(|display| display.height)
            .filter(|height| *height > 0)
            .or_else(|| {
                let display = gdk::Display::default()?;
                let monitors = display.monitors();
                (0..monitors.n_items())
                    .filter_map(|index| monitors.item(index)?.downcast::<gdk::Monitor>().ok())
                    .map(|monitor| monitor.geometry().height())
                    .max()
            });
        height.map(|height| preview_cards_fitting(height, slot_height))
    });
    let Some(room) = room else {
        return;
    };
    let mut stdout = std::io::stdout();
    let _ = writeln!(
        stdout,
        "{}\t{}",
        crate::preview_launch::PREVIEW_ROOM_SIGNAL,
        room
    );
    let _ = stdout.flush();
}

fn report_card_closed() {
    if std::io::stdout().is_terminal() {
        return;
    }
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{}", crate::preview_launch::PREVIEW_CLOSED_SIGNAL);
    let _ = stdout.flush();
}

fn report_card_suspended() {
    if std::io::stdout().is_terminal() {
        return;
    }
    let mut stdout = std::io::stdout();
    let _ = writeln!(
        stdout,
        "{}",
        crate::preview_launch::PREVIEW_SUSPENDED_SIGNAL
    );
    let _ = stdout.flush();
}

/// Announce that this card's first frame is on screen, whether or not it is
/// pinned. The daemon holds the rest of the stack back until it hears this.
fn report_card_shown() {
    if std::io::stdout().is_terminal() {
        return;
    }
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{}", crate::preview_launch::PREVIEW_SHOWN_SIGNAL);
    let _ = stdout.flush();
}

const PREVIEW_WIDTH: i32 = 190;
const PREVIEW_HEIGHT: i32 = 135;
const PREVIEW_EDGE_MARGIN: i32 = 24;
const PREVIEW_BOTTOM_SAFE_OFFSET: i32 = 80;
const PREVIEW_FRAME_INSET: i32 = 5;
const PREVIEW_CORNER_MARGIN: i32 = 6;
/// The upload bar starts this far from the frame's left edge.
const PREVIEW_UPLOAD_BAR_INSET: i32 = 14;
/// Space between the bar and the round cancel button.
const PREVIEW_UPLOAD_BAR_GAP: i32 = 10;
const PREVIEW_SHADOW_PAD: i32 = 10;
/// The card's CSS corner radius, in unscaled pixels.
const PREVIEW_CARD_RADIUS: i32 = 16;
/// How often a compact card verifies that its corner and clip still hold.
const COMPACT_CARD_LAYOUT_CHECK: Duration = Duration::from_millis(250);
const PREVIEW_STACK_TOP_MARGIN: i32 = 24;
const PREVIEW_SLOT_MOTION_MS: u64 = 180;
/// How long a finished upload keeps its result on the card, matching the
/// Windows card's own success and failure pauses.
const PREVIEW_UPLOAD_SUCCESS_MS: u64 = 1600;
const PREVIEW_UPLOAD_FAILURE_MS: u64 = 2200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewDismissAction {
    Close,
    Hide,
}

fn preview_dimensions(scale: f64) -> (i32, i32) {
    let width = ((PREVIEW_WIDTH as f64) * scale).round() as i32;
    let height = ((PREVIEW_HEIGHT as f64) * scale).round() as i32;
    (width.max(1), height.max(1))
}

fn preview_chrome_padding() -> i32 {
    PREVIEW_FRAME_INSET * 2 + PREVIEW_SHADOW_PAD * 2
}

/// One card's height in the stack, including the chrome padding the CSS
/// reserves around the framed image.
pub(crate) fn preview_card_slot_height(scale: f64) -> i32 {
    preview_dimensions(scale).1 + preview_chrome_padding()
}

/// How many cards fit between the bottom slot and the top of the screen. A
/// display always keeps room for the newest card, even when it is shorter than
/// one slot.
pub(crate) fn preview_cards_fitting(display_height: i32, slot_height: i32) -> usize {
    if slot_height <= 0 {
        return 1;
    }
    let available = display_height
        - (PREVIEW_EDGE_MARGIN + PREVIEW_BOTTOM_SAFE_OFFSET)
        - PREVIEW_STACK_TOP_MARGIN;
    (available / slot_height).max(1) as usize
}

fn preview_side(position: &str) -> PreviewSide {
    match position {
        "Right" => PreviewSide::Right,
        _ => PreviewSide::Left,
    }
}

fn desktop_value_contains(desktop: Option<&str>, needle: &str) -> bool {
    desktop
        .unwrap_or_default()
        .split([':', ';', ','])
        .any(|part| part.trim().eq_ignore_ascii_case(needle))
}

fn is_gnome_wayland_session_from_env(
    wayland_display: Option<&str>,
    desktop: Option<&str>,
    desktop_session: Option<&str>,
) -> bool {
    let is_wayland = wayland_display.is_some_and(|value| !value.trim().is_empty());
    let is_gnome = desktop_value_contains(desktop, "GNOME")
        || desktop_value_contains(desktop_session, "gnome");
    is_wayland && is_gnome
}

fn is_gnome_wayland_session() -> bool {
    is_gnome_wayland_session_from_env(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var("DESKTOP_SESSION").ok().as_deref(),
    )
}

fn should_emit_extension_events(layer_shell_active: bool) -> bool {
    // Layer-shell surfaces are not MetaWindows, so the GNOME helper cannot
    // raise them. Regular windows always announce themselves.
    !layer_shell_active
}

const PREVIEW_TRACKED_TITLE: &str = "ApexShot Preview";
const PREVIEW_TRACKED_ROLE: &str = "preview";
const PREVIEW_TRACKED_NAMESPACE: &str = "apexshot-capture-preview";

fn preview_should_stay_on_top(pinned: bool) -> bool {
    pinned
}

fn apply_preview_stacking(
    window: Option<&Window>,
    preview_id: &str,
    emit_extension_events: bool,
    stay_on_top: bool,
) {
    if emit_extension_events {
        if stay_on_top {
            crate::gnome_integration::emit_tracked_window_opened(
                preview_id,
                std::process::id(),
                &t(PREVIEW_TRACKED_TITLE),
                PREVIEW_TRACKED_ROLE,
                PREVIEW_TRACKED_NAMESPACE,
            );
        } else {
            crate::gnome_integration::emit_tracked_window_closed(preview_id);
        }
    }

    let Some(window) = window else {
        return;
    };
    if let Err(err) = request_x11_always_on_top(window, stay_on_top) {
        if stay_on_top && !is_non_x11_surface_error(&err) {
            eprintln!("Preview stacking warning: {err}");
        }
    }
}

/// Run `action` once the compositor has presented the first frame of the
/// window's mapped surface.
///
/// A window that is only mapped is not yet a MetaWindow the desktop helper
/// can find: announcing the card before that frame exists lets a title-only
/// match pin an older card instead. The second paint request is the earliest
/// point the first frame is known to be on screen; a surface that never draws
/// still runs the action after a short fallback.
fn after_first_presented_frame(window: &Window, action: impl FnOnce() + 'static) {
    let action: Rc<RefCell<Option<Box<dyn FnOnce()>>>> =
        Rc::new(RefCell::new(Some(Box::new(action))));
    let ran = Rc::new(Cell::new(false));
    let start: Rc<dyn Fn()> = Rc::new(move || {
        if ran.replace(true) {
            return;
        }
        if let Some(action) = action.borrow_mut().take() {
            action();
        }
    });

    if window.is_mapped() {
        arm_first_frame_wait(window, start);
    } else {
        window.connect_map(move |window| arm_first_frame_wait(window, start.clone()));
    }
}

/// Wait through the frame clock, or the fallback when the surface never draws.
fn arm_first_frame_wait(window: &Window, start: Rc<dyn Fn()>) {
    if let Some(clock) = window.frame_clock() {
        let start = start.clone();
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        let handler_slot = handler.clone();
        let painted = Cell::new(false);
        let id = clock.connect_after_paint(move |clock| {
            // The frame after this one starts only once the compositor has
            // presented this one.
            if !painted.replace(true) {
                clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
                return;
            }
            start();
            if let Some(id) = handler_slot.borrow_mut().take() {
                clock.disconnect(id);
            }
        });
        *handler.borrow_mut() = Some(id);
    }
    glib::timeout_add_local_once(Duration::from_millis(300), move || start());
}

/// Whether the card must shrink to a compact window.
///
/// A compositing manager is what makes the monitor-sized transparent fallback
/// surface see-through. Without one, its whole area paints black and covers
/// the desktop, so the card becomes a small window showing only itself.
fn compact_x11_card_needed(layer_shell_active: bool) -> bool {
    if layer_shell_active {
        return false;
    }
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let Ok(x11_display) = display.downcast::<X11Display>() else {
        return false;
    };
    !x11_display.is_composited()
}

/// The XID of a window's live X11 surface.
fn x11_window_id(window: &Window) -> Result<u32, String> {
    let surface = window
        .surface()
        .ok_or_else(|| "missing GTK surface".to_string())?;
    let x11_surface = surface
        .downcast::<X11Surface>()
        .map_err(|_| "surface is not X11 (compositor does not expose X11 backend)".to_string())?;
    u32::try_from(x11_surface.xid())
        .map_err(|_| "X11 window id is out of range for xproto window type".to_string())
}

/// A rounded rectangle as full-width rows: one per row in each corner band
/// plus one for the straight middle, so the X11 Shape extension can clip the
/// card to its CSS outline. Each row is `(x, y, width, height)`.
fn rounded_rect_rows(width: i32, height: i32, radius: i32) -> Vec<(i32, i32, i32, i32)> {
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let radius = radius.clamp(0, width.min(height) / 2);
    if radius == 0 {
        return vec![(0, 0, width, height)];
    }

    let mut rows = Vec::new();
    for y in 0..radius {
        // Distance from the corner circle's centre, one radius into the rect.
        let dy = radius - y;
        let inset = radius - (f64::from(radius * radius - dy * dy)).sqrt().floor() as i32;
        rows.push((inset, y, width - inset * 2, 1));
    }
    let middle_height = height - radius * 2;
    if middle_height > 0 {
        rows.push((0, radius, width, middle_height));
    }
    for y in 0..radius {
        // The bottom band mirrors the top one: the edge row is the narrowest.
        let dy = y + 1;
        let inset = radius - (f64::from(radius * radius - dy * dy)).sqrt().floor() as i32;
        rows.push((inset, height - radius + y, width - inset * 2, 1));
    }
    rows
}

/// The compact card window's top-left corner in logical pixels.
fn compact_card_target(
    width: i32,
    height: i32,
    side: PreviewSide,
    monitor: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (monitor_x, monitor_y, monitor_width, monitor_height) = monitor;
    let x = match side {
        PreviewSide::Left => monitor_x + PREVIEW_EDGE_MARGIN,
        PreviewSide::Right => monitor_x + monitor_width - PREVIEW_EDGE_MARGIN - width,
    };
    let y =
        monitor_y + monitor_height - (PREVIEW_EDGE_MARGIN + PREVIEW_BOTTOM_SAFE_OFFSET) - height;
    (x, y)
}

/// Move a compact card's window to its corner of the chosen monitor.
///
/// A compositor-free X11 session has no layer surface and GTK cannot move a
/// top-level window, so the position is set on the X window itself. GDK works
/// in logical coordinates and X11 in device pixels, hence the scale factor.
fn position_compact_card(
    window: &Window,
    side: PreviewSide,
    monitor: (i32, i32, i32, i32),
) -> Result<(), String> {
    let xid = x11_window_id(window)?;
    let (conn, _screen_num) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let geometry = conn
        .get_geometry(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;

    let scale = window.scale_factor().max(1);
    let (x, y) = compact_card_target(
        i32::from(geometry.width) / scale,
        i32::from(geometry.height) / scale,
        side,
        monitor,
    );

    conn.configure_window(
        xid,
        &xproto::ConfigureWindowAux::new().x(x * scale).y(y * scale),
    )
    .map_err(|e| e.to_string())?
    .check()
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Whether the compact card is clipped to its outline and sits in its corner.
///
/// A window manager can manage or reparent the window well after it mapped and
/// undo both, so the layout is checked rather than assumed.
fn compact_card_layout_holds(
    window: &Window,
    side: PreviewSide,
    monitor: (i32, i32, i32, i32),
) -> Result<bool, String> {
    let xid = x11_window_id(window)?;
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn
        .setup()
        .roots
        .get(screen_num)
        .map(|screen| screen.root)
        .ok_or_else(|| "missing X11 root window".to_string())?;
    let geometry = conn
        .get_geometry(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;

    let scale = window.scale_factor().max(1);
    let (target_x, target_y) = compact_card_target(
        i32::from(geometry.width) / scale,
        i32::from(geometry.height) / scale,
        side,
        monitor,
    );

    let shape = conn
        .shape_query_extents(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let origin = conn
        .translate_coordinates(xid, root, 0, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;

    Ok(shape.bounding_shaped
        && i32::from(origin.dst_x) == target_x * scale
        && i32::from(origin.dst_y) == target_y * scale)
}

/// Clip a compact card's window to the card's rounded outline, so the shadow
/// padding around it is not painted at all on an uncomposited session.
fn shape_compact_card(window: &Window) -> Result<(), String> {
    let xid = x11_window_id(window)?;
    let (conn, _screen_num) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let geometry = conn
        .get_geometry(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;

    let scale = window.scale_factor().max(1);
    let pad = PREVIEW_SHADOW_PAD * scale;
    let width = i32::from(geometry.width) - pad * 2;
    let height = i32::from(geometry.height) - pad * 2;
    let rectangles: Vec<xproto::Rectangle> =
        rounded_rect_rows(width, height, PREVIEW_CARD_RADIUS * scale)
            .into_iter()
            .filter_map(|(x, y, rect_width, rect_height)| {
                Some(xproto::Rectangle {
                    x: i16::try_from(x + pad).ok()?,
                    y: i16::try_from(y + pad).ok()?,
                    width: u16::try_from(rect_width).ok()?,
                    height: u16::try_from(rect_height).ok()?,
                })
            })
            .collect();
    if rectangles.is_empty() {
        return Ok(());
    }

    conn.shape_rectangles(
        SO::SET,
        SK::BOUNDING,
        ClipOrdering::UNSORTED,
        xid,
        0,
        0,
        &rectangles,
    )
    .map_err(|e| e.to_string())?
    .check()
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn apply_compact_card_layout(window: &Window, side: PreviewSide, monitor: (i32, i32, i32, i32)) {
    if let Err(err) = position_compact_card(window, side, monitor) {
        if !is_non_x11_surface_error(&err) {
            eprintln!("Preview compact warning: failed to place the card: {err}");
        }
    }
    if let Err(err) = shape_compact_card(window) {
        if !is_non_x11_surface_error(&err) {
            eprintln!("Preview compact warning: failed to shape the card: {err}");
        }
    }
}

/// Re-place and re-shape the compact card whenever it maps, then keep checking
/// it: a window manager can manage or reparent the window long after the map
/// and undo both the corner and the clip, so a fixed number of passes races it.
fn schedule_compact_card_layout(window: &Window, side: PreviewSide, monitor: (i32, i32, i32, i32)) {
    let window_weak = window.downgrade();
    let checking = Rc::new(Cell::new(false));
    let warned = Rc::new(Cell::new(false));

    let apply_now = {
        let window_weak = window_weak.clone();
        move || {
            let window_weak = window_weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(window) = window_weak.upgrade() {
                    apply_compact_card_layout(&window, side, monitor);
                }
            });
        }
    };
    let apply_now = Rc::new(apply_now);

    let verify = {
        let window_weak = window_weak.clone();
        let checking = checking.clone();
        let warned = warned.clone();
        move || {
            let window_weak = window_weak.clone();
            let checking = checking.clone();
            let warned = warned.clone();
            glib::timeout_add_local(COMPACT_CARD_LAYOUT_CHECK, move || {
                let Some(window) = window_weak.upgrade() else {
                    checking.set(false);
                    return ControlFlow::Break;
                };
                // A hidden card is not on screen; its next map starts over.
                if !window.is_mapped() {
                    checking.set(false);
                    return ControlFlow::Break;
                }

                match compact_card_layout_holds(&window, side, monitor) {
                    Ok(true) => {}
                    Ok(false) => apply_compact_card_layout(&window, side, monitor),
                    Err(err) => {
                        if !is_non_x11_surface_error(&err) && !warned.replace(true) {
                            eprintln!(
                                "Preview compact warning: failed to check the card layout: {err}"
                            );
                        }
                    }
                }
                ControlFlow::Continue
            });
        }
    };
    let verify = Rc::new(verify);

    let start_checking = {
        let verifying = verify.clone();
        let checking = checking.clone();
        move || {
            if !checking.replace(true) {
                verifying();
            }
        }
    };
    let start_checking = Rc::new(start_checking);

    let on_map = {
        let apply_now = apply_now.clone();
        let start_checking = start_checking.clone();
        move || {
            apply_now();
            start_checking();
        }
    };
    let on_map = Rc::new(on_map);

    let mapped = on_map.clone();
    window.connect_map(move |_| mapped());
    if window.is_mapped() {
        on_map();
    }
}

/// Keep the fallback surface out of the maximized state.
///
/// The fallback covers the whole monitor, so the compositor auto-maximizes it,
/// and a maximized window ignores always-on-top: it sits in the normal layer
/// and any window opened later covers the card. Giving up maximization keeps
/// the same frame and the always-on-top state the card asks for.
fn keep_fallback_window_unmaximized(window: &Window) {
    window.connect_maximized_notify(|window| {
        if window.is_maximized() {
            window.unmaximize();
        }
    });
}

fn initial_preview_pinned(auto_close_enabled: bool) -> bool {
    !auto_close_enabled
}

fn preview_dismiss_action(action: &str) -> PreviewDismissAction {
    match action {
        "Hide" => PreviewDismissAction::Hide,
        _ => PreviewDismissAction::Close,
    }
}

fn should_dismiss_for_behavior(currently_pinned: bool, behavior_enabled: bool) -> bool {
    behavior_enabled || !currently_pinned
}

/// Whether a successful Quick Access upload should dismiss the preview overlay.
fn should_close_preview_after_upload(close_after_uploading: bool) -> bool {
    close_after_uploading
}

/// Where a card sits in its stack, and the glide between slots.
///
/// A card moves up by growing its bottom offset: the fallback surface uses the
/// chrome's bottom margin, a layer surface its bottom edge margin. Both are
/// plain values, so the glide runs on frame-clock ticks instead of CSS.
struct CardSlotStack {
    window: glib::WeakRef<Window>,
    chrome: GtkBox,
    layer_shell: bool,
    /// A compact card keeps its own place, so slots never move it.
    compact: bool,
    base_bottom: i32,
    slot_height: i32,
    current: Cell<i32>,
    target: Cell<i32>,
    start_offset: Cell<i32>,
    started: Cell<Instant>,
    ticking: Cell<bool>,
    suspended: Rc<Cell<bool>>,
}

impl CardSlotStack {
    fn bottom_offset_for(&self, slot: usize) -> i32 {
        self.slot_height
            .saturating_mul(i32::try_from(slot).unwrap_or(i32::MAX))
    }
}

fn ease_out_cubic(progress: f64) -> f64 {
    let remaining = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - remaining * remaining * remaining
}

fn card_slot_apply(slot: &CardSlotStack, offset: i32) {
    let Some(window) = slot.window.upgrade() else {
        return;
    };
    let bottom = slot.base_bottom + offset;
    if slot.layer_shell {
        window.set_margin(Edge::Bottom, bottom);
    } else {
        slot.chrome.set_margin_bottom(bottom);
    }
    slot.current.set(offset);
}

fn card_slot_tick(slot: &Rc<CardSlotStack>) -> ControlFlow {
    if slot.suspended.get() {
        slot.ticking.set(false);
        return ControlFlow::Break;
    }
    let total = PREVIEW_SLOT_MOTION_MS as f64 / 1000.0;
    let progress = (slot.started.get().elapsed().as_secs_f64() / total).min(1.0);
    let eased = ease_out_cubic(progress);
    let start = slot.start_offset.get() as f64;
    let target = slot.target.get() as f64;
    card_slot_apply(slot, (start + (target - start) * eased).round() as i32);
    if progress >= 1.0 {
        slot.ticking.set(false);
        ControlFlow::Break
    } else {
        ControlFlow::Continue
    }
}

/// Glide to a slot. Before the first map, and while the card is suspended,
/// the slot applies at once.
fn card_slot_move_to(slot: &Rc<CardSlotStack>, index: usize) {
    if slot.compact {
        return;
    }
    let target = slot.bottom_offset_for(index);
    let Some(window) = slot.window.upgrade() else {
        slot.target.set(target);
        return;
    };
    if !window.is_mapped() || slot.suspended.get() {
        slot.target.set(target);
        card_slot_apply(slot, target);
        return;
    }
    if !slot.ticking.get() && slot.current.get() == target {
        return;
    }
    slot.start_offset.set(slot.current.get());
    slot.target.set(target);
    slot.started.set(Instant::now());
    if !slot.ticking.get() {
        slot.ticking.set(true);
        let tick_slot = slot.clone();
        slot.chrome
            .add_tick_callback(move |_, _| card_slot_tick(&tick_slot));
    }
}

#[derive(Debug, Error)]
pub enum CapturePreviewError {
    #[error("Screenshot file not found: {0}")]
    MissingFile(PathBuf),

    #[error("Failed to convert screenshot path to file URI")]
    InvalidPath,

    #[error("Clipboard tool not found (install wl-clipboard or xclip)")]
    ClipboardToolNotFound,

    #[error("Clipboard command failed")]
    ClipboardCommandFailed,

    #[error("Failed to open target: {0}")]
    OpenTargetError(String),

    #[error("Failed to open editor: {0}")]
    EditorOpenError(String),
}

pub fn show_capture_preview_overlay(path: PathBuf) -> Result<(), CapturePreviewError> {
    let display = preview_display_from_env();
    show_capture_preview_overlay_on_display(path, display)
}

pub fn show_capture_preview_overlay_on_display(
    path: PathBuf,
    display: Option<CaptureDisplay>,
) -> Result<(), CapturePreviewError> {
    let probe = PreviewStartupProbe::from_env(path.clone());
    probe.log("preview-entry");

    if !path.exists() {
        return Err(CapturePreviewError::MissingFile(path));
    }

    probe.log("path-exists-confirmed");

    // Force-set GIO_LAUNCHED_DESKTOP_FILE to the main app's desktop entry.
    // This process may have been spawned by the daemon, which sets its own
    // GIO_LAUNCHED_DESKTOP_FILE pointing to the autostart daemon desktop file.
    // We MUST override it so GNOME Shell shows "ApexShot" with the correct icon
    // instead of "GTK Application" or "ApexShot Daemon".
    if let Some(desktop_path) = crate::app_identity::desktop_file_for_portal() {
        std::env::set_var("GIO_LAUNCHED_DESKTOP_FILE", desktop_path);
        std::env::set_var(
            "GIO_LAUNCHED_DESKTOP_FILE_PID",
            std::process::id().to_string(),
        );
    } else {
        let app_id = std::env::var("APEXSHOT_APP_ID")
            .unwrap_or_else(|_| crate::app_identity::app_id().to_string());
        if let Ok(desktop_path) = crate::hotkeys::ensure_desktop_entry_pub(&app_id) {
            std::env::set_var("GIO_LAUNCHED_DESKTOP_FILE", &desktop_path);
            std::env::set_var(
                "GIO_LAUNCHED_DESKTOP_FILE_PID",
                std::process::id().to_string(),
            );
        }
    }

    // Use the main app ID so GNOME Shell can find the desktop file and icon.
    // G_APPLICATION_NON_UNIQUE allows multiple processes with the same ID
    // (e.g. settings + preview running simultaneously).
    probe.log("before-gtk-application-build");
    let app = gtk4::Application::builder()
        .application_id(crate::app_identity::app_id())
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    probe.log("after-gtk-application-build");

    let path_clone = path.clone();
    let probe_activate = probe.clone();
    app.connect_activate(move |app| {
        probe_activate.log("activate-enter");
        crate::capture::editor::ui_support::apply_theme_to_gtk();
        let pid = std::process::id();
        let preview_id = generate_preview_id(pid);
        probe_activate.log("before-setup-preview-window");

        setup_preview_window(
            app,
            &path_clone,
            preview_id,
            probe_activate.clone(),
            display,
        );
    });

    probe.log("before-app-run");
    app.run_with_args(&[""]);
    probe.log("after-app-run");
    Ok(())
}

fn preview_display_from_env() -> Option<CaptureDisplay> {
    Some(CaptureDisplay {
        x: std::env::var("APEXSHOT_PREVIEW_SCREEN_X")
            .ok()?
            .parse()
            .ok()?,
        y: std::env::var("APEXSHOT_PREVIEW_SCREEN_Y")
            .ok()?
            .parse()
            .ok()?,
        width: std::env::var("APEXSHOT_PREVIEW_SCREEN_WIDTH")
            .ok()?
            .parse()
            .ok()?,
        height: std::env::var("APEXSHOT_PREVIEW_SCREEN_HEIGHT")
            .ok()?
            .parse()
            .ok()?,
    })
    .filter(|display| display.width > 0 && display.height > 0)
}

fn setup_preview_window(
    app: &gtk4::Application,
    path: &Path,
    preview_id: String,
    probe: PreviewStartupProbe,
    target_display: Option<CaptureDisplay>,
) {
    probe.log("setup-preview-window-enter");
    let startup = probe.startup;
    let path = path.to_path_buf();
    let renames_enabled = preview_renames_enabled();
    let card_copy = preview_card_copy();
    let card_copy_done = Rc::new(Cell::new(false));
    // Every action reads this at the moment it runs, so a rename the daemon
    // reports over stdin moves the whole card to the final file.
    let current_path = Rc::new(RefCell::new(path.clone()));
    let final_path_received = Rc::new(Cell::new(!renames_enabled));
    let used_reported = Rc::new(Cell::new(false));
    // The daemon keeps the saved name when an action runs before the final
    // path arrives, because this card already showed the old one.
    let mark_used: Rc<dyn Fn()> = {
        let final_path_received = final_path_received.clone();
        let used_reported = used_reported.clone();
        Rc::new(move || {
            if !renames_enabled || final_path_received.get() || used_reported.get() {
                return;
            }
            used_reported.set(true);
            use std::io::Write;
            let mut stdout = std::io::stdout();
            let _ = writeln!(stdout, "{}", crate::preview_launch::PREVIEW_USED_SIGNAL);
            let _ = stdout.flush();
        })
    };
    // One bump per Quick Access preview, independent of telemetry.
    let screenshot_count = crate::studio_nudges::bump_screenshot();

    static INIT_ICONS: Once = Once::new();
    INIT_ICONS.call_once(|| {
        relm4_icons::initialize_icons(
            crate::capture::editor::window::icon_names::GRESOURCE_BYTES,
            crate::capture::editor::window::icon_names::RESOURCE_PREFIX,
        );
    });
    probe.log("before-install-preview-css");
    install_preview_css();
    probe.log("after-install-preview-css");
    probe.log("before-load-config");
    let config = load_config();
    probe.log("after-load-config");
    let side = preview_side(&config.quick_access_position);
    let (preview_width, preview_height) = preview_dimensions(config.quick_access_overlay_size);
    let slot_height = preview_card_slot_height(config.quick_access_overlay_size);
    let chrome_pad = preview_chrome_padding();
    let dismiss_action = preview_dismiss_action(&config.quick_access_auto_close_action);
    let dismiss_after_dragging = config.quick_access_close_after_dragging;
    let start_pinned = initial_preview_pinned(config.quick_access_auto_close_enabled);
    let auto_close_seconds = config.quick_access_auto_close_interval as u64;

    probe.log("before-window-build");
    let appwin = ApplicationWindow::builder()
        .application(app)
        .title(t("ApexShot Preview"))
        .icon_name(crate::app_identity::icon_name())
        .default_width(preview_width + chrome_pad)
        .default_height(preview_height + chrome_pad)
        .resizable(false)
        .decorated(false)
        .build();
    probe.log("after-window-build");
    // Upcast to Window for all the helper functions that expect &Window
    let window: Window = appwin.upcast();
    window.add_css_class("capture-preview-window");
    probe.log("before-configure-window-positioning");
    let layer_shell_active =
        configure_window_positioning(&window, side, preview_width, target_display);
    probe.log("after-configure-window-positioning");
    // Intentionally silent when layer-shell is unavailable — the fallback
    // (bottom-left placement via X11 input-region) works correctly on X11
    // and non-layer-shell Wayland compositors. Logging this at startup every
    // time a preview appears creates unnecessary noise in system journals.

    let emit_extension_events = should_emit_extension_events(layer_shell_active);
    let compact_x11 = compact_x11_card_needed(layer_shell_active);

    let probe_map = probe.clone();
    window.connect_map(move |_| {
        probe_map.log("window-map");
    });

    let probe_realize = probe.clone();
    window.connect_realize(move |_| {
        probe_realize.log("window-realize");
    });

    // On X11: set the window-type hint as soon as the native window is
    // realized (XID assigned) but BEFORE it is mapped/shown. This ensures
    // the compositor sees _NET_WM_WINDOW_TYPE_NOTIFICATION on the very first
    // MapNotify event and never starts an open/close animation.
    let window_type_hint = window.downgrade();
    window.connect_realize(move |_| {
        if let Some(win) = window_type_hint.upgrade() {
            suppress_x11_preview_window_type(&win);
        }
    });

    let first_frame_seen = Rc::new(RefCell::new(false));
    let first_frame_probe = probe.clone();
    let first_frame_seen_tick = first_frame_seen.clone();
    window.add_tick_callback(move |widget, _| {
        if !*first_frame_seen_tick.borrow() {
            *first_frame_seen_tick.borrow_mut() = true;
            first_frame_probe.log("first-frame-tick");
            widget.queue_draw();
            return ControlFlow::Break;
        }
        ControlFlow::Break
    });

    let pinned = Arc::new(AtomicBool::new(start_pinned));
    let edit_opened = Arc::new(AtomicBool::new(false));
    let save_dialog_open = Rc::new(Cell::new(false));
    let save_chooser: Rc<RefCell<Option<FileChooserNative>>> = Rc::new(RefCell::new(None));
    let auto_close_anchor = Arc::new(Mutex::new(Instant::now()));
    let source_bytes = Arc::new(Mutex::new(None::<Arc<Vec<u8>>>));
    let suspended = Rc::new(Cell::new(false));
    report_card_state(crate::preview_launch::PREVIEW_PINNED_SIGNAL, start_pinned);

    probe.log("before-build-preview-area");
    let preview_area = build_preview_area(
        path.to_path_buf(),
        preview_width,
        preview_height,
        startup,
        probe.clone(),
    );
    probe.log("after-build-preview-area");
    preview_area.set_widget_name("capture-preview-image");

    // Image frame: the screenshot sits inside with its own rounded corners
    let image_frame = GtkBox::new(Orientation::Vertical, 0);
    image_frame.set_widget_name("capture-preview-image-frame");
    image_frame.set_overflow(gtk4::Overflow::Hidden);
    image_frame.set_size_request(preview_width, preview_height);
    image_frame.set_margin_start(PREVIEW_FRAME_INSET);
    image_frame.set_margin_end(PREVIEW_FRAME_INSET);
    image_frame.set_margin_top(PREVIEW_FRAME_INSET);
    image_frame.set_margin_bottom(PREVIEW_FRAME_INSET);
    image_frame.append(&preview_area);

    let (close_btn, _) = corner_icon_button(
        crate::capture::editor::window::icon_names::DISMISS_REGULAR,
        &t("Close"),
        Align::Start,
        Align::Start,
    );
    close_btn.set_widget_name("preview-close-btn");
    close_btn.add_css_class("preview-close-btn");

    let (pin_btn, pin_icon) = corner_icon_button(
        crate::capture::editor::window::icon_names::VIEW_PIN,
        &t("Pin"),
        Align::End,
        Align::Start,
    );
    let (upload_btn, _) = corner_icon_button(
        crate::capture::editor::window::icon_names::ARROW_EXPORT_UP_REGULAR,
        &t("Upload to cloud"),
        Align::Start,
        Align::End,
    );
    let copy_btn = copy_pill_button(&t("Copy"));
    let save_btn = save_pill_button(&t("Save"));
    let (edit_btn, _) = corner_icon_button(
        crate::capture::editor::window::icon_names::custom::PENCIL_SYMBOLIC,
        &t("Edit"),
        Align::End,
        Align::End,
    );

    // Framed card: screenshot with corner actions and centered Copy / Save pills.
    let card = Overlay::new();
    card.set_widget_name("capture-preview-card");
    card.set_hexpand(false);
    card.set_vexpand(false);
    card.set_child(Some(&image_frame));
    card.add_overlay(&close_btn);
    card.add_overlay(&pin_btn);
    card.add_overlay(&upload_btn);
    card.add_overlay(&edit_btn);
    let action_pills = GtkBox::new(Orientation::Horizontal, 6);
    action_pills.set_halign(Align::Center);
    action_pills.set_valign(Align::Center);
    action_pills.append(&copy_btn);
    action_pills.append(&save_btn);
    card.add_overlay(&action_pills);
    card.set_measure_overlay(&close_btn, false);
    card.set_measure_overlay(&pin_btn, false);
    card.set_measure_overlay(&upload_btn, false);
    card.set_measure_overlay(&edit_btn, false);
    card.set_measure_overlay(&action_pills, false);

    // A quiet hint on the tenth, thirtieth and sixtieth lifetime capture.
    // It is a measure-transparent overlay so the card keeps exactly the
    // geometry the layer-shell placement measured before it existed.
    let editor_hint_shown = crate::studio_nudges::should_show_editor_hint(screenshot_count)
        && !crate::studio_entitlement::studio_unlocked();
    if editor_hint_shown {
        let hint = Button::with_label(&t("Edit: add a background, frame, or 3D tilt."));
        hint.set_has_frame(false);
        hint.set_focusable(false);
        hint.add_css_class("preview-hint");
        hint.set_halign(Align::Center);
        hint.set_valign(Align::End);
        hint.set_margin_bottom(PREVIEW_CORNER_MARGIN);
        hint.set_tooltip_text(Some(&t("Open in the editor")));
        card.add_overlay(&hint);
        card.set_measure_overlay(&hint, false);
        let edit_btn_hint = edit_btn.clone();
        hint.connect_clicked(move |_| edit_btn_hint.emit_clicked());
    }

    // The first capture the organizer renamed explains where its name came
    // from. It shares the quiet slot with the editor hint, so the two never
    // appear together. The card is built before the rename on a normal
    // capture, so the hint may also arrive with the final path below.
    let name_hint_shown = !editor_hint_shown && crate::studio_nudges::take_name_hint();
    if name_hint_shown {
        add_name_hint(&card);
    }
    let preview_hint_shown = Rc::new(Cell::new(editor_hint_shown || name_hint_shown));

    // The explicit upload's dimmed surface. It follows the Windows card: the
    // status sits in the upper half, a thin bar runs along the bottom beside a
    // round X, and a check or X glyph tops the result. It covers only the
    // framed capture and is measure-transparent, so placement geometry holds.
    let upload_dim = Overlay::new();
    upload_dim.set_widget_name("capture-preview-upload");
    upload_dim.set_halign(Align::Fill);
    upload_dim.set_valign(Align::Fill);
    upload_dim.set_margin_start(PREVIEW_FRAME_INSET);
    upload_dim.set_margin_end(PREVIEW_FRAME_INSET);
    upload_dim.set_margin_top(PREVIEW_FRAME_INSET);
    upload_dim.set_margin_bottom(PREVIEW_FRAME_INSET);
    upload_dim.set_visible(false);

    // Uploading: the label fills the room above the bottom row, whose 30 px
    // cancel button leaves it about 99 px; its 0.56 text alignment puts the
    // text centre near the Windows card's 0.41 of the frame.
    let upload_title = Label::new(Some(&t("Uploading…")));
    upload_title.add_css_class("preview-upload-title");
    upload_title.set_halign(Align::Center);
    upload_title.set_justify(gtk4::Justification::Center);
    upload_title.set_wrap(true);
    upload_title.set_max_width_chars(24);
    upload_title.set_vexpand(true);
    upload_title.set_yalign(0.56);

    let upload_bar = ProgressBar::new();
    upload_bar.add_css_class("preview-upload-progress");
    upload_bar.set_hexpand(true);
    upload_bar.set_valign(Align::Center);
    upload_bar.set_size_request(0, 6);

    let upload_cancel = Button::new();
    let upload_cancel_icon =
        gtk4::Image::from_icon_name(crate::capture::editor::window::icon_names::DISMISS_REGULAR);
    upload_cancel_icon.set_pixel_size(14);
    upload_cancel.set_child(Some(&upload_cancel_icon));
    upload_cancel.add_css_class("preview-upload-x");
    upload_cancel.set_halign(Align::End);
    upload_cancel.set_valign(Align::Center);
    upload_cancel.set_tooltip_text(Some(&t("Cancel")));
    upload_cancel.update_property(&[gtk4::accessible::Property::Label(&t("Cancel"))]);

    let upload_bottom = GtkBox::new(Orientation::Horizontal, PREVIEW_UPLOAD_BAR_GAP);
    upload_bottom.set_margin_start(PREVIEW_UPLOAD_BAR_INSET);
    upload_bottom.set_margin_end(PREVIEW_CORNER_MARGIN);
    upload_bottom.set_margin_bottom(PREVIEW_CORNER_MARGIN);
    upload_bottom.append(&upload_bar);
    upload_bottom.append(&upload_cancel);

    let upload_uploading = GtkBox::new(Orientation::Vertical, 0);
    upload_uploading.set_halign(Align::Fill);
    upload_uploading.set_valign(Align::Fill);
    upload_uploading.append(&upload_title);
    upload_uploading.append(&upload_bottom);
    upload_dim.add_overlay(&upload_uploading);

    // The terminal result: a glyph over one short status. The link, the usage
    // lines and any error detail go to the notification instead.
    let upload_glyph = gtk4::Image::from_icon_name(
        crate::capture::editor::window::icon_names::custom::CHECK_SYMBOLIC,
    );
    upload_glyph.add_css_class("preview-upload-glyph");
    upload_glyph.set_pixel_size(26);
    upload_glyph.set_visible(false);

    let upload_status = Label::new(None);
    upload_status.add_css_class("preview-upload-title");
    upload_status.set_halign(Align::Center);
    upload_status.set_justify(gtk4::Justification::Center);
    upload_status.set_wrap(true);
    upload_status.set_max_width_chars(24);

    let upload_retry = Button::with_label(&t("Copy link"));
    upload_retry.add_css_class("preview-upload-action");
    upload_retry.set_tooltip_text(Some(&t("Copy link")));
    let upload_close = Button::with_label(&t("Close"));
    upload_close.add_css_class("preview-upload-action");
    upload_close.set_tooltip_text(Some(&t("Close")));
    let upload_actions = GtkBox::new(Orientation::Horizontal, 6);
    upload_actions.set_halign(Align::Center);
    upload_actions.set_visible(false);
    upload_actions.append(&upload_retry);
    upload_actions.append(&upload_close);

    let upload_terminal = GtkBox::new(Orientation::Vertical, 6);
    upload_terminal.set_halign(Align::Center);
    upload_terminal.set_valign(Align::Center);
    upload_terminal.set_margin_start(10);
    upload_terminal.set_margin_end(10);
    upload_terminal.set_margin_bottom(8);
    upload_terminal.set_visible(false);
    upload_terminal.append(&upload_glyph);
    upload_terminal.append(&upload_status);
    upload_terminal.append(&upload_actions);
    upload_dim.add_overlay(&upload_terminal);

    card.add_overlay(&upload_dim);
    card.set_measure_overlay(&upload_dim, false);

    let upload_ui = PreviewUploadUi {
        card: card.clone(),
        dim: upload_dim,
        uploading: upload_uploading,
        terminal: upload_terminal,
        glyph: upload_glyph,
        title: upload_title,
        status: upload_status,
        bar: upload_bar,
        cancel: upload_cancel,
        retry: upload_retry,
        close: upload_close,
        actions: upload_actions,
        upload: upload_btn.clone(),
        controls: Rc::new(vec![
            close_btn.clone(),
            pin_btn.clone(),
            upload_btn.clone(),
            edit_btn.clone(),
            copy_btn.clone(),
            save_btn.clone(),
        ]),
    };
    let upload_state = PreviewUploadState::new();
    let upload_state_cancel = upload_state.clone();
    let upload_ui_cancel = upload_ui.clone();
    upload_ui
        .cancel
        .connect_clicked(move |_| cancel_preview_upload(&upload_state_cancel, &upload_ui_cancel));

    let upload_state_retry = upload_state.clone();
    let upload_ui_retry = upload_ui.clone();
    let window_retry = window.downgrade();
    let action_retry = dismiss_action;
    upload_ui.retry.connect_clicked(move |_| {
        if upload_state_retry.delivering.get() {
            return;
        }
        let Some(payload) = upload_state_retry.delivery.borrow().clone() else {
            return;
        };
        start_preview_upload_delivery(
            payload.url,
            payload.heads_up,
            true,
            upload_state_retry.clone(),
            upload_ui_retry.clone(),
            window_retry.clone(),
            action_retry,
        );
    });

    let window_close = window.downgrade();
    upload_ui.close.connect_clicked(move |_| {
        if let Some(window) = window_close.upgrade() {
            window.close();
        }
    });

    let chrome = GtkBox::new(Orientation::Vertical, 0);
    chrome.set_widget_name("capture-preview-chrome");
    chrome.set_hexpand(false);
    chrome.set_vexpand(false);
    // The preview floats over the desktop with no themed window root of its
    // own, so it carries the theme class itself.
    if !crate::capture::editor::ui_support::prefers_dark_glass_theme() {
        chrome.add_css_class("editor-theme-light");
    }
    chrome.append(&card);

    probe.log("after-card-assembly");

    probe.log("before-window-child-setup");
    let mut slot_base_bottom = PREVIEW_EDGE_MARGIN + PREVIEW_BOTTOM_SAFE_OFFSET;
    let mut compact_monitor = (0, 0, 1280, 720);
    if layer_shell_active {
        let layer_shell_root = Overlay::new();
        layer_shell_root.set_child(Some(&chrome));
        add_frame_keeper(&layer_shell_root);
        window.set_child(Some(&layer_shell_root));
    } else {
        // Keep a monitor-sized transparent fallback surface so the card can stay
        // bottom-left even when layer-shell is unavailable.
        let (fallback_min_x, fallback_min_y, fallback_width, fallback_height) = target_display
            .map(|display| (display.x, display.y, display.width, display.height))
            .or_else(|| {
                gdk::Display::default().map(|display| {
                    let monitors = display.monitors();
                    let mut min_x = i32::MAX;
                    let mut min_y = i32::MAX;
                    let mut max_x = i32::MIN;
                    let mut max_y = i32::MIN;

                    for i in 0..monitors.n_items() {
                        if let Some(obj) = monitors.item(i) {
                            if let Ok(monitor) = obj.downcast::<gdk::Monitor>() {
                                let geometry = monitor.geometry();
                                min_x = min_x.min(geometry.x());
                                min_y = min_y.min(geometry.y());
                                max_x = max_x.max(geometry.x() + geometry.width());
                                max_y = max_y.max(geometry.y() + geometry.height());
                            }
                        }
                    }

                    if min_x == i32::MAX
                        || min_y == i32::MAX
                        || max_x == i32::MIN
                        || max_y == i32::MIN
                    {
                        (0, 0, 1280, 720)
                    } else {
                        (min_x, min_y, (max_x - min_x).max(1), (max_y - min_y).max(1))
                    }
                })
            })
            .unwrap_or((0, 0, 1280, 720));
        compact_monitor = (
            fallback_min_x,
            fallback_min_y,
            fallback_width,
            fallback_height,
        );

        if compact_x11 {
            // With no compositor a transparent surface paints black, so the
            // card becomes a small window showing only itself and takes its
            // corner from the X window rather than from chrome margins.
            window.set_default_size(preview_width + chrome_pad, preview_height + chrome_pad);
            slot_base_bottom = 0;
            chrome.set_margin_start(0);
            chrome.set_margin_end(0);
            chrome.set_margin_top(0);
            chrome.set_margin_bottom(0);
            let compact_root = Overlay::new();
            compact_root.set_child(Some(&chrome));
            add_frame_keeper(&compact_root);
            window.set_child(Some(&compact_root));
        } else {
            let fallback_window_width =
                fallback_width.max(preview_width + chrome_pad + PREVIEW_EDGE_MARGIN * 2);
            let fallback_window_height = fallback_height.max(
                preview_height
                    + chrome_pad
                    + (PREVIEW_EDGE_MARGIN * 2)
                    + PREVIEW_BOTTOM_SAFE_OFFSET,
            );
            window.set_default_size(fallback_window_width, fallback_window_height);

            let fallback_shell = Overlay::new();
            fallback_shell.set_widget_name("capture-preview-fallback-shell");
            fallback_shell.set_hexpand(true);
            fallback_shell.set_vexpand(true);
            fallback_shell.set_halign(Align::Fill);
            fallback_shell.set_valign(Align::Fill);

            let fallback_backdrop = GtkBox::new(Orientation::Vertical, 0);
            fallback_backdrop.set_hexpand(true);
            fallback_backdrop.set_vexpand(true);
            fallback_backdrop.set_size_request(fallback_window_width, fallback_window_height);
            fallback_shell.set_child(Some(&fallback_backdrop));
            fallback_shell.set_size_request(fallback_window_width, fallback_window_height);

            chrome.set_halign(match side {
                PreviewSide::Left => Align::Start,
                PreviewSide::Right => Align::End,
            });
            chrome.set_valign(Align::End);
            let target_left = target_display
                .map(|display| (display.x - fallback_min_x).max(0))
                .unwrap_or(0);
            let target_right = target_display
                .map(|display| (fallback_min_x + fallback_width - display.x - display.width).max(0))
                .unwrap_or(0);
            let target_bottom = target_display
                .map(|display| {
                    (fallback_min_y + fallback_height - display.y - display.height).max(0)
                })
                .unwrap_or(0);
            chrome.set_margin_start(if side == PreviewSide::Left {
                target_left + PREVIEW_EDGE_MARGIN
            } else {
                0
            });
            chrome.set_margin_end(if side == PreviewSide::Right {
                target_right + PREVIEW_EDGE_MARGIN
            } else {
                0
            });
            chrome.set_margin_top(PREVIEW_EDGE_MARGIN);
            slot_base_bottom = target_bottom + PREVIEW_EDGE_MARGIN + PREVIEW_BOTTOM_SAFE_OFFSET;
            chrome.set_margin_bottom(slot_base_bottom);
            fallback_shell.add_overlay(&chrome);
            fallback_shell.set_measure_overlay(&chrome, false);
            add_frame_keeper(&fallback_shell);

            window.set_child(Some(&fallback_shell));
        }
    }
    probe.log("after-window-child-setup");

    probe.log("before-window-present");
    window.present();
    probe.log("after-window-present");
    if let Some(kind) = card_copy {
        crate::utils::clipboard::copy_card_capture_when_window_active(
            &window,
            current_path.clone(),
            kind,
            card_copy_done.clone(),
        );
    }
    if is_gnome_wayland_session() {
        register_gnome_preview(target_display);
    }

    let use_fallback_input_region = !layer_shell_active;
    let reapply_input_region =
        install_fallback_input_region_tracking(&window, &card, suspended.clone());

    let card_slot = Rc::new(CardSlotStack {
        window: window.downgrade(),
        chrome: chrome.clone(),
        layer_shell: layer_shell_active,
        compact: compact_x11,
        base_bottom: slot_base_bottom,
        slot_height,
        current: Cell::new(0),
        target: Cell::new(0),
        start_offset: Cell::new(0),
        started: Cell::new(Instant::now()),
        ticking: Cell::new(false),
        suspended: suspended.clone(),
    });

    start_card_updates(
        current_path.clone(),
        final_path_received.clone(),
        card.clone(),
        preview_hint_shown.clone(),
        editor_hint_shown,
        card_copy,
        card_copy_done.clone(),
        CardStdinControls {
            window: window.downgrade(),
            chrome: chrome.clone(),
            suspended: suspended.clone(),
            slot: card_slot,
            reapply_input_region,
            auto_close_anchor: auto_close_anchor.clone(),
            dismiss_action,
            compact: compact_x11,
        },
    );
    report_card_room(target_display, slot_height, compact_x11.then_some(1));

    if use_fallback_input_region {
        keep_fallback_window_unmaximized(&window);

        if compact_x11 {
            schedule_compact_card_layout(&window, side, compact_monitor);
        }

        let window_fallback_stacking = window.downgrade();
        let pinned_map = pinned.clone();
        window.connect_map(move |_| {
            if !preview_should_stay_on_top(pinned_map.load(Ordering::Relaxed)) {
                return;
            }
            let window_fallback_stacking = window_fallback_stacking.clone();
            glib::idle_add_local_once(move || {
                if let Some(window) = window_fallback_stacking.upgrade() {
                    if let Err(err) = request_x11_always_on_top(&window, true) {
                        if !is_non_x11_surface_error(&err) {
                            eprintln!(
                                "Preview fallback warning: failed to enable always-on-top persistence: {err}"
                            );
                        }
                    }
                }
            });
        });

        let window_fallback_reassert = window.downgrade();
        let pinned_reassert = pinned.clone();
        window.connect_is_active_notify(move |_| {
            if !preview_should_stay_on_top(pinned_reassert.load(Ordering::Relaxed)) {
                return;
            }
            if let Some(window) = window_fallback_reassert.upgrade() {
                if let Err(err) = request_x11_always_on_top(&window, true) {
                    if !is_non_x11_surface_error(&err) {
                        eprintln!(
                            "Preview fallback warning: failed to reassert always-on-top state: {err}"
                        );
                    }
                }
            }
        });

        let window_fallback_watchdog = window.downgrade();
        let pinned_watchdog = pinned.clone();
        glib::timeout_add_seconds_local(2, move || {
            let Some(window) = window_fallback_watchdog.upgrade() else {
                return ControlFlow::Break;
            };
            if !preview_should_stay_on_top(pinned_watchdog.load(Ordering::Relaxed)) {
                return ControlFlow::Continue;
            }

            if let Err(err) = request_x11_always_on_top(&window, true) {
                if is_non_x11_surface_error(&err) {
                    return ControlFlow::Break;
                }

                eprintln!(
                    "Preview fallback warning: periodic always-on-top reassert failed: {err}"
                );
            }

            ControlFlow::Continue
        });
    }

    let current_path_actions = current_path.clone();
    let mark_used_actions = mark_used.clone();
    let window_actions = window.downgrade();
    let card_actions = card.clone();
    let pinned_actions = pinned.clone();
    let edit_opened_actions = edit_opened.clone();
    let auto_close_anchor_actions = auto_close_anchor.clone();
    let source_bytes_actions = source_bytes.clone();
    let pin_icon_actions = pin_icon.clone();
    let edit_btn_actions = edit_btn.clone();
    let copy_btn_actions = copy_btn.clone();
    let save_btn_actions = save_btn.clone();
    let upload_btn_actions = upload_btn.clone();
    let close_btn_actions = close_btn.clone();
    let pin_btn_actions = pin_btn.clone();
    let startup_actions = startup;
    let dismiss_action_actions = dismiss_action;
    let start_pinned_actions = start_pinned;
    let preview_id_actions = preview_id.clone();
    let emit_extension_events_actions = emit_extension_events;
    let save_dialog_open_actions = save_dialog_open.clone();
    let save_chooser_actions = save_chooser.clone();
    let upload_state_actions = upload_state.clone();
    let upload_ui_actions = upload_ui.clone();

    glib::idle_add_local_once(move || {
        let Some(window) = window_actions.upgrade() else {
            return;
        };

        let current_path_drag = current_path_actions.clone();
        let mark_used_drag = mark_used_actions.clone();
        let upload_state_drag = upload_state_actions.clone();
        let drag_source = DragSource::new();
        drag_source.set_actions(gdk::DragAction::COPY);
        // The content is rebuilt when a drag starts so it names the file the
        // card shows at that moment, not the one it opened with.
        let opened_uri = file_uri(current_path_drag.borrow().as_path());
        if let Ok(uri) = opened_uri {
            drag_source.set_content(Some(&drag_content_provider(&uri)));
        }
        drag_source.connect_prepare(move |_, _, _| {
            // Windows starts a card drag only while it is idle: a drag would
            // otherwise dismiss the card and take an active upload with it.
            if upload_state_drag.phase.get() != PreviewUploadPhase::Idle {
                return None;
            }
            mark_used_drag();
            let path = current_path_drag.borrow();
            file_uri(path.as_path())
                .ok()
                .map(|uri| drag_content_provider(&uri))
        });
        let drag_paintable = WidgetPaintable::new(Some(&card_actions));
        drag_source.set_icon(Some(&drag_paintable), 24, 24);

        let window_weak_drag = window.downgrade();
        let pinned_drag = pinned_actions.clone();
        let edit_opened_drag = edit_opened_actions.clone();
        let upload_state_drag_end = upload_state_actions.clone();
        drag_source.connect_drag_end(move |_, _, _| {
            if edit_opened_drag.load(Ordering::Relaxed) {
                return;
            }
            if upload_state_drag_end.phase.get() != PreviewUploadPhase::Idle {
                return;
            }
            if !should_dismiss_for_behavior(
                pinned_drag.load(Ordering::Relaxed),
                dismiss_after_dragging,
            ) {
                return;
            }
            if let Some(window) = window_weak_drag.upgrade() {
                dismiss_preview_window(&window, dismiss_action_actions);
            }
        });
        // Keep drag on the full card. Overlay buttons still win short clicks;
        // only a drag past the threshold starts DND.
        card_actions.add_controller(drag_source);
        // The card accepts its own drag so late replies cannot cancel a drop.
        window.add_controller(own_drag_drop_target());

        let window_weak_close = window.downgrade();
        close_btn_actions.connect_clicked(move |_| {
            if let Some(window) = window_weak_close.upgrade() {
                window.close();
            }
        });

        if start_pinned_actions {
            pin_icon_actions.set_icon_name(Some(crate::capture::editor::window::icon_names::PIN));
            pin_btn_actions.add_css_class("preview-pinned");
            pin_btn_actions.set_tooltip_text(Some(&t("Unpin")));
        }
        let pin_state = pinned_actions.clone();
        let auto_close_anchor_pin = auto_close_anchor_actions.clone();
        let pin_icon_click = pin_icon_actions.clone();
        let pin_btn_click = pin_btn_actions.clone();
        let window_weak_pin = window.downgrade();
        let preview_id_pin = preview_id_actions.clone();
        let emit_pin = emit_extension_events_actions;
        pin_btn_actions.connect_clicked(move |_| {
            let now_pinned = !pin_state.load(Ordering::Relaxed);
            pin_state.store(now_pinned, Ordering::Relaxed);
            report_card_state(crate::preview_launch::PREVIEW_PINNED_SIGNAL, now_pinned);

            if !now_pinned {
                if let Ok(mut anchor) = auto_close_anchor_pin.lock() {
                    *anchor = Instant::now();
                }
            }

            if now_pinned {
                pin_icon_click.set_icon_name(Some(crate::capture::editor::window::icon_names::PIN));
                pin_btn_click.add_css_class("preview-pinned");
                pin_btn_click.set_tooltip_text(Some(&t("Unpin")));
            } else {
                pin_icon_click
                    .set_icon_name(Some(crate::capture::editor::window::icon_names::VIEW_PIN));
                pin_btn_click.remove_css_class("preview-pinned");
                pin_btn_click.set_tooltip_text(Some(&t("Pin")));
            }

            apply_preview_stacking(
                window_weak_pin.upgrade().as_ref(),
                &preview_id_pin,
                emit_pin,
                preview_should_stay_on_top(now_pinned),
            );
        });

        let current_path_copy = current_path_actions.clone();
        let mark_used_copy = mark_used_actions.clone();
        let preview_hint_shown_copy = preview_hint_shown.clone();
        copy_btn_actions.connect_clicked(move |_| {
            mark_used_copy();
            let path = current_path_copy.borrow().clone();
            if let Err(e) = copy_screenshot_to_clipboard(&path) {
                eprintln!("Copy failed: {e}");
                return;
            }
            maybe_show_cloud_nudge(&path, screenshot_count, preview_hint_shown_copy.get());
        });

        // With copy-after-capture on, the capture is already on the clipboard
        // and the Copy pill rarely gets clicked, so the preview opening counts
        // as that copy. Show the card just after the result so the capture is
        // seen first.
        if load_config().after_capture_copy_file_to_clipboard {
            let current_path_nudge = current_path_actions.clone();
            let preview_hint_shown_nudge = preview_hint_shown.clone();
            let window_nudge = window.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                let Some(window) = window_nudge.upgrade() else {
                    return;
                };
                if !window.is_visible() {
                    return;
                }
                let path = current_path_nudge.borrow().clone();
                maybe_show_cloud_nudge(&path, screenshot_count, preview_hint_shown_nudge.get());
            });
        }

        let current_path_save_as = current_path_actions.clone();
        let mark_used_save_as = mark_used_actions.clone();
        let window_weak_save_as = window.downgrade();
        let save_dialog_open_click = save_dialog_open_actions;
        let save_chooser_click = save_chooser_actions;
        save_btn_actions.connect_clicked(move |_| {
            if save_dialog_open_click.get() {
                return;
            }
            let Some(parent) = window_weak_save_as.upgrade() else {
                return;
            };
            mark_used_save_as();
            save_dialog_open_click.set(true);

            let save_dialog_open_done = save_dialog_open_click.clone();
            let save_chooser_done = save_chooser_click.clone();
            let path = current_path_save_as.borrow().clone();
            let chooser = crate::capture::save_dialog::show_save_dialog(
                Some(&parent),
                path,
                move |_destination| {
                    save_dialog_open_done.set(false);
                    *save_chooser_done.borrow_mut() = None;
                },
            );
            *save_chooser_click.borrow_mut() = Some(chooser);
        });

        let current_path_upload = current_path_actions.clone();
        let mark_used_upload = mark_used_actions.clone();
        let upload_btn_retry = upload_btn_actions.downgrade();
        let upload_ui_click = upload_ui_actions.clone();
        let upload_state_click = upload_state_actions.clone();
        let window_weak_upload = window.downgrade();
        let dismiss_action_upload = dismiss_action_actions;
        upload_btn_actions.connect_clicked(move |_| {
            if !upload_state_click.is_idle() {
                return;
            }

            mark_used_upload();
            let config = load_config();
            if crate::cloud::sign_in::needs_apexshot_sign_in(&config) {
                let retry_button = upload_btn_retry.clone();
                let retry_path = current_path_upload.clone();
                crate::cloud::sign_in::prompt_for_upload(None, move || {
                    if let Some(button) = retry_button.upgrade() {
                        if button.is_mapped() {
                            button.emit_clicked();
                            return;
                        }
                    }
                    // The preview may already be gone, so this card can be the
                    // process's only window. The shared helper holds the
                    // application open until the upload finishes instead of
                    // letting the card's close end the process mid-request.
                    crate::cloud::sign_in::upload_after_sign_in(retry_path.borrow().clone());
                });
                return;
            }
            if !crate::cloud::upload::is_configured(&config) {
                let (title, body) = crate::cloud::upload::not_configured_notification(&config);
                crate::utils::notify::desktop_notification_important(&title, &body);
                return;
            }

            let Some(generation) = upload_state_click.begin() else {
                return;
            };
            upload_ui_click.show_uploading();
            upload_state_click.signal(true);

            let path = current_path_upload.borrow().clone();
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("apexshot"));
            let mut command = Command::new(exe);
            command
                .arg("upload-internal")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    // A missing helper or a spawn refusal is a normal failed
                    // upload: restore the card and let the user retry.
                    fail_preview_upload(&upload_state_click, &upload_ui_click, &error.to_string());
                    return;
                }
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                fail_preview_upload(
                    &upload_state_click,
                    &upload_ui_click,
                    &t("ApexShot lost contact with the upload worker."),
                );
                return;
            };
            let child_slot = Rc::new(RefCell::new(Some(child)));
            upload_state_click.supervise(generation, child_slot.clone());
            let (sender, receiver) =
                std::sync::mpsc::channel::<(u64, crate::cloud::upload_helper::UploadEvent)>();
            std::thread::spawn(move || {
                use std::io::BufRead;
                let reader = std::io::BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    let Some(event) = crate::cloud::upload_helper::parse_line(&line) else {
                        continue;
                    };
                    if sender.send((generation, event)).is_err() {
                        return;
                    }
                }
            });
            poll_preview_upload(
                receiver,
                child_slot,
                upload_state_click.clone(),
                upload_ui_click.clone(),
                window_weak_upload.clone(),
                dismiss_action_upload,
                generation,
            );
        });

        let current_path_edit = current_path_actions.clone();
        let mark_used_edit = mark_used_actions.clone();
        let source_bytes_edit = source_bytes_actions.clone();
        let edit_opened_btn = edit_opened_actions.clone();
        let window_weak_edit = window.downgrade();
        edit_btn_actions.connect_clicked(move |_| {
            mark_used_edit();
            let path = current_path_edit.borrow().clone();
            if !path.exists() {
                let cached_bytes = source_bytes_edit
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                if let Some(bytes) = cached_bytes {
                    if let Err(e) = std::fs::write(&path, bytes.as_slice()) {
                        eprintln!("Edit failed: could not restore missing screenshot file: {e}");
                        return;
                    }
                } else {
                    eprintln!("Edit failed: screenshot path no longer exists");
                    return;
                }
            }

            if crate::preview_launch::should_use_direct_editor_launch() {
                if let Err(e) = crate::capture::open_image_editor(path.clone()) {
                    eprintln!("Edit failed: {e}");
                    return;
                }
            } else {
                let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("apexshot"));
                if let Err(e) = Command::new(&exe).arg("edit").arg(&path).spawn() {
                    eprintln!("Edit failed: {e}");
                    return;
                }
            }

            edit_opened_btn.store(true, Ordering::Relaxed);

            if let Some(window) = window_weak_edit.upgrade() {
                window.close();
            }
        });

        if probe.enabled {
            eprintln!(
                "[preview] deferred actions initialized at {}ms for {}",
                startup_actions.elapsed().as_millis(),
                current_path_actions.borrow().display()
            );
        }
    });

    let key_controller = EventControllerKey::builder()
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();

    let window_weak_esc = window.downgrade();
    let upload_state_esc = upload_state.clone();
    let upload_ui_esc = upload_ui.clone();
    key_controller.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            // Escape aborts the request itself while it is still running,
            // instead of hiding the card over an upload that keeps going.
            if upload_state_esc.phase.get() == PreviewUploadPhase::Uploading {
                cancel_preview_upload(&upload_state_esc, &upload_ui_esc);
                return glib::Propagation::Stop;
            }
            if let Some(window) = window_weak_esc.upgrade() {
                window.close();
            }
            return glib::Propagation::Stop;
        }
        if key == Key::Return || key == Key::KP_Enter || key == Key::space {
            // Let a focused upload button activate itself. The card otherwise
            // swallows these keys so no background action can fire from them.
            if let Some(window) = window_weak_esc.upgrade() {
                if focused_upload_action(&window, &upload_ui_esc) {
                    return glib::Propagation::Proceed;
                }
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_controller);

    let window_weak_timeout = window.downgrade();
    let pinned_timeout = pinned.clone();
    let edit_opened_timeout = edit_opened.clone();
    let save_dialog_open_timeout = save_dialog_open.clone();
    let auto_close_anchor_timeout = auto_close_anchor.clone();
    let suspended_timeout = suspended.clone();
    let upload_state_timeout = upload_state.clone();
    let timeout_dismiss_action = dismiss_action;
    glib::timeout_add_seconds_local(1, move || {
        if edit_opened_timeout.load(Ordering::Relaxed) {
            return ControlFlow::Break;
        }

        // A capture is in progress: the card waits without counting down.
        if suspended_timeout.get() {
            return ControlFlow::Continue;
        }

        // An upload and its result pause auto-close just as the Windows card
        // restarts its timer in every non-idle state.
        if !upload_state_timeout.is_idle() {
            if let Ok(mut anchor) = auto_close_anchor_timeout.lock() {
                *anchor = Instant::now();
            }
            return ControlFlow::Continue;
        }

        if save_dialog_open_timeout.get() {
            if let Ok(mut anchor) = auto_close_anchor_timeout.lock() {
                *anchor = Instant::now();
            }
            return ControlFlow::Continue;
        }

        let auto_close_elapsed = auto_close_anchor_timeout
            .lock()
            .map(|anchor| anchor.elapsed().as_secs())
            .unwrap_or(0);

        if !pinned_timeout.load(Ordering::Relaxed) && auto_close_elapsed >= auto_close_seconds {
            if let Some(window) = window_weak_timeout.upgrade() {
                dismiss_preview_window(&window, timeout_dismiss_action);
            }
            return ControlFlow::Break;
        }

        ControlFlow::Continue
    });

    let app_close = app.clone();
    let edit_opened_close = edit_opened.clone();
    let preview_id_close = preview_id.clone();
    let upload_state_close = upload_state.clone();
    window.connect_close_request(move |_| {
        // Closing the card takes an in-flight request and any copy attempt with
        // it, and releases the daemon's uploading signal before the window
        // disappears.
        shutdown_preview_upload(&upload_state_close);
        report_card_closed();
        // A card opened from the preview (sign-in, Cloud nudge) is its own
        // window, so the preview closing must not take it down with the
        // application. With the preview alone, this quits as before.
        if !edit_opened_close.load(Ordering::Relaxed) && app_close.windows().len() <= 1 {
            app_close.quit();
        }
        if emit_extension_events {
            crate::gnome_integration::emit_tracked_window_closed(&preview_id_close);
        }
        glib::Propagation::Proceed
    });

    let upload_state_destroy = upload_state.clone();
    window.connect_destroy(move |_| {
        // A destroyed window may skip close-request; the child must still die
        // and the signal must not stay raised for the stack.
        shutdown_preview_upload(&upload_state_destroy);
    });

    let current_path_source_bytes = current_path.clone();
    let source_bytes_cache = source_bytes.clone();
    glib::idle_add_local_once(move || {
        let path = current_path_source_bytes.borrow().clone();
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(mut cache) = source_bytes_cache.lock() {
                *cache = Some(Arc::new(bytes));
            }
        }
    });

    // Pin owns always-on-top. Unpinned previews stay in the corner but other
    // windows can cover them. Editor / capture overlay use their own tracked IDs.
    // Both announcements wait for the card's first presented frame: until then
    // the desktop helper has no window of ours to find, and pinning by title
    // alone would land on an older card.
    after_first_presented_frame(&window, report_card_shown);

    let window_stacking = window.downgrade();
    let preview_id_stacking = preview_id.clone();
    let pinned_stacking = pinned.clone();
    after_first_presented_frame(&window, move || {
        let Some(window) = window_stacking.upgrade() else {
            return;
        };
        if preview_should_stay_on_top(pinned_stacking.load(Ordering::Relaxed)) {
            apply_preview_stacking(
                Some(&window),
                &preview_id_stacking,
                emit_extension_events,
                true,
            );
        }
    });

    if let Some(surface) = window.surface() {
        if let Ok(_x11_surface) = surface.downcast::<X11Surface>() {
            // On X11 the extension is not used; no additional signal needed.
        }
    }
}

fn register_gnome_preview(display: Option<CaptureDisplay>) {
    let pid = std::process::id() as i64;
    let window_title = t(PREVIEW_TRACKED_TITLE);
    std::thread::spawn(move || {
        let Ok(connection) = zbus::blocking::Connection::session() else {
            return;
        };
        let _ = connection.call_method(
            Some(crate::gnome_shell::shell_overlay_bus_name()),
            "/org/apexshot/ShellOverlay",
            Some("org.apexshot.ShellOverlay"),
            "RegisterQuickAccessV2",
            &(crate::app_identity::app_id(), window_title.as_str(), pid),
        );
        let Some(display) = display else {
            return;
        };
        if crate::app_identity::portal_only() {
            let result = connection.call_method(
                Some(crate::gnome_shell::shell_overlay_bus_name()),
                "/org/apexshot/ShellOverlay",
                Some("org.apexshot.ShellOverlay"),
                "PositionQuickAccessV2",
                &(
                    crate::app_identity::app_id(),
                    window_title,
                    pid,
                    display.x,
                    display.y,
                ),
            );
            if !matches!(
                result,
                Err(zbus::Error::MethodError(name, _, _))
                    if name.as_str() == "org.freedesktop.DBus.Error.UnknownMethod"
            ) {
                return;
            }
        }
        let _ = connection.call_method(
            Some(crate::gnome_shell::shell_overlay_bus_name()),
            "/org/apexshot/ShellOverlay",
            Some("org.apexshot.ShellOverlay"),
            "PositionQuickAccess",
            &(pid, display.x, display.y),
        );
    });
}

/// On X11, set `_NET_WM_WINDOW_TYPE_NOTIFICATION` so the preview card:
///  - does **not** appear in the taskbar / dock
///  - stays above other windows without needing always-on-top tricks
///
/// Called from `connect_realize` so the hints are in place before the first
/// MapNotify.
fn suppress_x11_preview_window_type(window: &Window) {
    let Some(surface) = window.surface() else {
        return;
    };
    let Ok(x11_surface) = surface.downcast::<X11Surface>() else {
        return; // Wayland path — layer-shell already handles this correctly
    };
    let Ok(xid) = u32::try_from(x11_surface.xid()) else {
        return;
    };
    let Ok((conn, _)) = x11rb::connect(None) else {
        return;
    };

    // Transparent windows must stay composited on X11: bypassing the
    // compositor paints their transparent areas black.

    // _NET_WM_WINDOW_TYPE = _NET_WM_WINDOW_TYPE_NOTIFICATION
    // Notification windows skip the taskbar and compositor open/close animations.
    if let (Ok(type_cookie), Ok(notif_cookie)) = (
        conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE"),
        conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE_NOTIFICATION"),
    ) {
        if let (Ok(type_reply), Ok(notif_reply)) = (type_cookie.reply(), notif_cookie.reply()) {
            let _ = conn.change_property32(
                xproto::PropMode::REPLACE,
                xid,
                type_reply.atom,
                xproto::AtomEnum::ATOM,
                &[notif_reply.atom],
            );
        }
    }

    let _ = conn.flush();
}

fn install_preview_css() {
    if let Some(display) = gdk::Display::default() {
        let provider = CssProvider::new();
        provider.load_from_data(
            "
            .capture-preview-window {
                background: transparent;
                transition: none;
                transition-duration: 0s;
                animation: none;
                animation-duration: 0s;
            }

            .capture-preview-window,
            .capture-preview-window:backdrop {
                background-color: transparent;
                background-image: none;
                box-shadow: none;
            }

            window.capture-preview-window,
            window.capture-preview-window:backdrop,
            window.capture-preview-window > * {
                background-color: transparent;
                background-image: none;
                box-shadow: none;
                transition: none;
                transition-duration: 0s;
                animation: none;
                animation-duration: 0s;
            }

            #capture-preview-fallback-shell,
            #capture-preview-fallback-shell > * {
                background-color: transparent;
                background-image: none;
                box-shadow: none;
            }

            #capture-preview-chrome {
                background-color: transparent;
                background-image: none;
                box-shadow: none;
                padding: 10px;
            }

            #capture-preview-card {
                background-color: #141414;
                border-radius: 16px;
                border: 1px solid rgba(255, 255, 255, 0.10);
                box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
                padding: 0;
                outline-width: 0;
            }

            #capture-preview-image-frame {
                border-radius: 12px;
                border: 1px solid rgba(255, 255, 255, 0.04);
            }

            #capture-preview-image {
                border-radius: 0;
            }

            button.preview-corner-btn {
                min-width: 30px;
                min-height: 30px;
                padding: 0;
                border-radius: 10px;
                border: 1px solid rgba(255, 255, 255, 0.12);
                background: rgba(18, 18, 18, 0.92);
                background-image: none;
                color: rgba(255, 255, 255, 0.92);
                box-shadow: none;
                outline-width: 0;
                transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
            }

            button.preview-corner-btn:hover {
                background: rgba(42, 42, 42, 0.96);
                background-image: none;
                color: #ffffff;
            }

            button.preview-corner-btn:active {
                background: rgba(12, 12, 12, 0.96);
                background-image: none;
                color: rgba(255, 255, 255, 0.88);
            }

            button.preview-corner-btn:focus,
            button.preview-corner-btn:focus-visible {
                outline: none;
                box-shadow: none;
            }

            button.preview-corner-btn.preview-pinned {
                background: rgba(255, 255, 255, 0.16);
                background-image: none;
            }

            button.preview-close-btn:hover,
            button.preview-close-btn:hover:focus {
                background: #e81123;
                background-image: none;
                border-color: transparent;
                color: #ffffff;
            }

            button.preview-close-btn:active {
                background: #c50f1f;
                background-image: none;
                color: #ffffff;
            }

            button.preview-copy-btn {
                min-width: 52px;
                min-height: 30px;
                padding: 0 10px;
                border-radius: 999px;
                border: none;
                background: #f3f4f6;
                background-image: none;
                color: #111111;
                font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
                font-size: 13px;
                font-weight: 600;
                letter-spacing: 0.01em;
                box-shadow: none;
                outline-width: 0;
                transition: background 120ms ease, color 120ms ease;
            }

            button.preview-copy-btn:hover {
                background: #ffffff;
                background-image: none;
                color: #111111;
            }

            button.preview-copy-btn:active {
                background: #e5e7eb;
                background-image: none;
                color: #111111;
            }

            button.preview-copy-btn:focus,
            button.preview-copy-btn:focus-visible {
                outline: none;
                box-shadow: none;
            }

            button.preview-hint {
                min-height: 22px;
                padding: 0 6px;
                border-radius: 999px;
                border: none;
                background: rgba(18, 18, 18, 0.86);
                background-image: none;
                color: rgba(255, 255, 255, 0.86);
                font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
                font-size: 10px;
                font-weight: 500;
                box-shadow: none;
                outline-width: 0;
            }

            button.preview-hint:hover {
                background: rgba(42, 42, 42, 0.94);
                background-image: none;
                color: #ffffff;
            }

            button.preview-hint:active {
                background: rgba(12, 12, 12, 0.94);
                background-image: none;
                color: rgba(255, 255, 255, 0.88);
            }

            button.preview-hint:focus,
            button.preview-hint:focus-visible {
                outline: none;
                box-shadow: none;
            }

            /* The explicit upload dims the framed capture and shows its own
             * progress and result, matching the Windows result card: a thin
             * bottom bar beside a round X, then a glyph over the status. */
            #capture-preview-upload {
                background-color: rgba(10, 10, 10, 0.70);
                border-radius: 12px;
            }

            .preview-upload-title {
                color: #ffffff;
                font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
                font-size: 13px;
                font-weight: 600;
                text-shadow: 0 1px 2px rgba(0, 0, 0, 0.45);
            }

            .preview-upload-glyph {
                color: #ffffff;
            }

            /* GTK's progressbar style carries a large minimum width. Clear it
             * on the widget and its parts so the bar can stop at the cancel
             * button instead of pushing it past the framed image. */
            progressbar.preview-upload-progress {
                min-width: 0;
            }

            progressbar.preview-upload-progress trough {
                min-width: 0;
                min-height: 6px;
                border-radius: 999px;
                border: none;
                outline: none;
                box-shadow: none;
                background-color: rgba(255, 255, 255, 0.22);
                background-image: none;
            }

            progressbar.preview-upload-progress progress {
                min-width: 0;
                min-height: 6px;
                border-radius: 999px;
                border: none;
                outline: none;
                box-shadow: none;
                background-color: #ffffff;
                background-image: none;
            }

            /* The 28 px minimum plus the 1 px border makes the 30 px round
             * cancel the Windows card puts in the bottom-right corner. */
            button.preview-upload-action {
                min-height: 22px;
                padding: 0 12px;
                border-radius: 999px;
                border: 1px solid rgba(255, 255, 255, 0.22);
                background: rgba(18, 18, 18, 0.86);
                background-image: none;
                color: #ffffff;
                font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
                font-size: 11px;
                font-weight: 600;
                box-shadow: none;
            }

            button.preview-upload-action:hover {
                background: rgba(42, 42, 42, 0.94);
                background-image: none;
                color: #ffffff;
            }

            button.preview-upload-action:active {
                background: rgba(12, 12, 12, 0.94);
                background-image: none;
                color: rgba(255, 255, 255, 0.88);
            }

            button.preview-upload-action:focus {
                outline: none;
                box-shadow: none;
            }

            button.preview-upload-action:focus-visible {
                outline: 2px solid rgba(255, 255, 255, 0.7);
                outline-offset: 1px;
            }

            button.preview-upload-action:disabled {
                color: rgba(255, 255, 255, 0.45);
                background: rgba(18, 18, 18, 0.60);
            }

            button.preview-upload-x {
                min-width: 28px;
                min-height: 28px;
                padding: 0;
                border-radius: 999px;
                border: 1px solid rgba(255, 255, 255, 0.22);
                background: rgba(18, 18, 18, 0.86);
                background-image: none;
                color: #ffffff;
                box-shadow: none;
                outline-width: 0;
            }

            button.preview-upload-x:hover {
                background: rgba(42, 42, 42, 0.94);
                background-image: none;
                color: #ffffff;
            }

            button.preview-upload-x:active {
                background: rgba(12, 12, 12, 0.94);
                background-image: none;
                color: rgba(255, 255, 255, 0.88);
            }

            button.preview-upload-x:focus {
                outline: none;
                box-shadow: none;
            }

            button.preview-upload-x:focus-visible {
                outline: 2px solid rgba(255, 255, 255, 0.7);
                outline-offset: 1px;
            }

            /* ── Light theme ──
             * The preview floats over the desktop with no themed window root,
             * so these hang off the class the chrome carries itself. */
            .editor-theme-light #capture-preview-card {
                background-color: #ffffff;
                border: 1px solid rgba(17, 24, 39, 0.10);
                box-shadow: 0 12px 32px rgba(17, 24, 39, 0.18);
            }

            .editor-theme-light #capture-preview-image-frame {
                border: 1px solid rgba(17, 24, 39, 0.06);
            }

            .editor-theme-light button.preview-corner-btn {
                border-color: rgba(17, 24, 39, 0.12);
                background: rgba(255, 255, 255, 0.94);
                color: rgba(29, 33, 41, 0.92);
            }

            .editor-theme-light button.preview-corner-btn:hover {
                background: #ffffff;
                color: #1d2129;
            }

            .editor-theme-light button.preview-corner-btn:active {
                background: rgba(17, 24, 39, 0.08);
                color: #1d2129;
            }

            .editor-theme-light button.preview-corner-btn.preview-pinned {
                background: rgba(17, 24, 39, 0.12);
            }

            .editor-theme-light button.preview-copy-btn {
                background: #1d2129;
                color: #ffffff;
            }

            .editor-theme-light button.preview-copy-btn:hover {
                background: #2b303b;
                color: #ffffff;
            }

            .editor-theme-light button.preview-copy-btn:active {
                background: #111827;
                color: #ffffff;
            }

            .editor-theme-light button.preview-hint {
                background: rgba(255, 255, 255, 0.92);
                color: #1d2129;
            }

            .editor-theme-light button.preview-hint:hover {
                background: #ffffff;
                color: #1d2129;
            }

            .editor-theme-light button.preview-hint:active {
                background: rgba(17, 24, 39, 0.08);
                color: #1d2129;
            }
            ",
        );

        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

/// Add the one-time automatic-naming hint to the card. It shares the quiet
/// slot with the editor hint, so callers only add it when that one is absent.
fn add_name_hint(card: &Overlay) {
    let hint = Button::new();
    let hint_label = Label::new(Some(&t(
        "Named from what you captured. Search it in History.",
    )));
    hint_label.set_wrap(true);
    hint_label.set_justify(gtk4::Justification::Center);
    hint_label.set_max_width_chars(26);
    hint.set_child(Some(&hint_label));
    hint.set_has_frame(false);
    hint.set_focusable(false);
    hint.add_css_class("preview-hint");
    hint.set_halign(Align::Center);
    hint.set_valign(Align::End);
    hint.set_margin_bottom(PREVIEW_CORNER_MARGIN);
    hint.set_tooltip_text(Some(&t("Open History")));
    card.add_overlay(&hint);
    card.set_measure_overlay(&hint, false);
    hint.connect_clicked(|_| {
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe).arg("history").spawn();
        }
    });
}

/// What the card can change from a daemon message: its place in the stack and
/// the suspend/resume/dismiss lifecycle.
struct CardStdinControls {
    window: glib::WeakRef<Window>,
    chrome: GtkBox,
    suspended: Rc<Cell<bool>>,
    /// Hiding a compact card means unmapping it; opacity would paint black.
    compact: bool,
    slot: Rc<CardSlotStack>,
    reapply_input_region: Rc<dyn Fn()>,
    auto_close_anchor: Arc<Mutex<Instant>>,
    dismiss_action: PreviewDismissAction,
}

/// Follow the daemon's lines on stdin. Path lines move the card's actions to
/// the current file: an interim line means the rule-based name is in place but
/// a background refine may still rename it, and only a final line means no
/// further rename can follow. The card was built before the rename, so this is
/// also the first moment the name hint can claim its slot. The same reader
/// carries the stack slot and the capture lifecycle messages; a card started
/// from a terminal has no pipe and simply skips all of it.
fn start_card_updates(
    current_path: Rc<RefCell<PathBuf>>,
    final_path_received: Rc<Cell<bool>>,
    card: Overlay,
    preview_hint_shown: Rc<Cell<bool>>,
    editor_hint_shown: bool,
    card_copy: Option<crate::utils::clipboard::CardCopy>,
    card_copy_done: Rc<Cell<bool>>,
    controls: CardStdinControls,
) {
    if std::io::stdin().is_terminal() {
        return;
    }

    let (message_tx, message_rx) = std::sync::mpsc::channel::<PreviewInput>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else {
                break;
            };
            if let Some(accepted) = parse_upload_notice_reply(&line) {
                crate::cloud::copy_link_notice::deliver_upload_notice_reply(accepted);
                continue;
            }
            if let Some(message) = parse_preview_input(&line) {
                if message_tx.send(message).is_err() {
                    break;
                }
            }
        }
    });

    glib::timeout_add_local(Duration::from_millis(50), move || loop {
        match message_rx.try_recv() {
            Ok(PreviewInput::Path { path, is_final }) => {
                // A copy that carries the file's path follows the rename, as
                // long as the card still owns the selection: the image bytes
                // are unchanged and the user's clipboard has not moved on.
                if card_copy == Some(crate::utils::clipboard::CardCopy::ImageAndFile)
                    && card_copy_done.get()
                {
                    if let Some(display) = gdk::Display::default() {
                        let clipboard = display.clipboard();
                        // Either GDK or the external helper may own the
                        // selection, and the file reference has to follow the
                        // rename through whichever one does.
                        let owned_by_gdk = clipboard.is_local();
                        let previous = current_path.borrow().clone();
                        let still_ours = owned_by_gdk
                            || crate::utils::clipboard::clipboard_lists_file(&previous);
                        if still_ours {
                            if let Err(err) = crate::utils::clipboard::recopy_card_capture(
                                &path,
                                crate::utils::clipboard::CardCopy::ImageAndFile,
                                owned_by_gdk,
                            ) {
                                eprintln!("Preview clipboard warning: {err}");
                            }
                        }
                    }
                }
                *current_path.borrow_mut() = path;
                // The rule-based name is the first moment the name hint can
                // claim its slot, even when the model may refine it later.
                if !editor_hint_shown
                    && !preview_hint_shown.get()
                    && crate::studio_nudges::take_name_hint()
                {
                    add_name_hint(&card);
                    preview_hint_shown.set(true);
                }
                // Only the final line means no further rename can follow, so
                // only it stops the card reporting a used path.
                if is_final {
                    final_path_received.set(true);
                }
            }
            Ok(PreviewInput::Slot(slot)) => card_slot_move_to(&controls.slot, slot),
            Ok(PreviewInput::Suspend) => suspend_card(&controls),
            Ok(PreviewInput::Resume) => resume_card(&controls),
            Ok(PreviewInput::Dismiss) => {
                if let Some(window) = controls.window.upgrade() {
                    dismiss_preview_window(&window, controls.dismiss_action);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return ControlFlow::Break,
        }
    });
}

/// GTK presents nothing for a frame in which no widget draws, so the
/// compositor would keep showing a suspended card's last frame. A one-pixel
/// area that draws nothing keeps every frame reaching the screen.
fn add_frame_keeper(overlay: &Overlay) {
    let keeper = DrawingArea::new();
    keeper.set_content_width(1);
    keeper.set_content_height(1);
    keeper.set_halign(Align::Start);
    keeper.set_valign(Align::Start);
    keeper.set_can_target(false);
    keeper.set_can_focus(false);
    keeper.set_draw_func(|_, _, _, _| {});
    overlay.add_overlay(&keeper);
    overlay.set_measure_overlay(&keeper, false);
}

/// Step out of the way of a starting capture without leaving the stack. The
/// daemon hears about it only once the compositor has shown the card hidden,
/// so a capture never picks the card up.
fn suspend_card(controls: &CardStdinControls) {
    if controls.suspended.replace(true) {
        report_card_suspended();
        return;
    }

    if controls.compact {
        // Without a compositor an invisible card still paints its window
        // black, so the compact card leaves the screen as a whole.
        controls.chrome.set_can_target(false);
        (controls.reapply_input_region)();
        let Some(window) = controls.window.upgrade() else {
            report_card_suspended();
            return;
        };
        window.set_visible(false);
        // X11 unmaps at once; the daemon hears as soon as it has.
        glib::timeout_add_local_once(Duration::from_millis(60), report_card_suspended);
        return;
    }

    controls.chrome.set_opacity(0.0);
    controls.chrome.set_can_target(false);
    (controls.reapply_input_region)();

    let Some(window) = controls.window.upgrade() else {
        report_card_suspended();
        return;
    };
    window.queue_draw();

    let acknowledged = Rc::new(Cell::new(false));
    if let Some(clock) = window.frame_clock() {
        let after_paint_ack = acknowledged.clone();
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        let handler_slot = handler.clone();
        let painted = Cell::new(false);
        let id = clock.connect_after_paint(move |clock| {
            // The frame after the hidden one starts only when the compositor
            // has presented the hidden one.
            if !painted.replace(true) {
                clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
                return;
            }
            if !after_paint_ack.replace(true) {
                report_card_suspended();
            }
            if let Some(id) = handler_slot.borrow_mut().take() {
                clock.disconnect(id);
            }
        });
        *handler.borrow_mut() = Some(id);
    }
    // A surface that is not drawing at all still answers the daemon in time.
    glib::timeout_add_local_once(Duration::from_millis(120), move || {
        if !acknowledged.replace(true) {
            report_card_suspended();
        }
    });
}

/// The capture is over: come back where the card was and restart the
/// auto-close clock.
fn resume_card(controls: &CardStdinControls) {
    controls.suspended.set(false);

    if controls.compact {
        // Showing the window maps it again, and the map handler re-applies
        // the corner, the shape, and always-on-top. `present()` would ask for
        // focus, which the capture's next card must not do.
        if let Some(window) = controls.window.upgrade() {
            window.set_visible(true);
        }
        controls.chrome.set_can_target(true);
        (controls.reapply_input_region)();
        if let Ok(mut anchor) = controls.auto_close_anchor.lock() {
            *anchor = Instant::now();
        }
        return;
    }

    controls.chrome.set_opacity(1.0);
    controls.chrome.set_can_target(true);
    (controls.reapply_input_region)();
    if let Ok(mut anchor) = controls.auto_close_anchor.lock() {
        *anchor = Instant::now();
    }
    if let Some(window) = controls.window.upgrade() {
        window.queue_draw();
    }
}

/// Count this Copy and offer the Cloud card when the nudge counters allow it.
///
/// The offer is a card of its own, so it no longer changes the preview's
/// geometry or keeps its auto-close running.
fn maybe_show_cloud_nudge(path: &Path, screenshots: u64, preview_hint_shown: bool) {
    // Every successful Copy counts, even when something else keeps the nudge
    // off this capture.
    crate::studio_nudges::bump_copy();
    // A quiet hint on the card and the nudge never share a capture.
    if preview_hint_shown {
        return;
    }

    let state = crate::studio_nudges::cloud_nudge_state();
    let config = load_config();
    let today = crate::studio_nudges::today_local();
    if !crate::studio_nudges::cloud_nudge_due(&state, &config, &today, screenshots) {
        return;
    }

    // Another window that advertises something owns the screen. Claiming the
    // promo slot first keeps the nudge counters untouched for the next copy.
    let Some(slot) = crate::promo_slot::try_claim(crate::promo_slot::KIND_CLOUD_INVITE) else {
        return;
    };
    crate::studio_nudges::mark_cloud_nudge_shown(&today);
    crate::usage_telemetry::record_cloud_nudge_shown();
    crate::cloud::sign_in::prompt_cloud_nudge(
        path.to_path_buf(),
        crate::studio_nudges::mark_cloud_nudge_dismissed,
        slot,
    );
}

fn icon_button(icon_name: &str, tooltip: &str) -> (Button, gtk4::Image) {
    let image = gtk4::Image::from_icon_name(icon_name);
    image.set_pixel_size(16);

    let button = Button::new();
    button.set_child(Some(&image));
    button.set_tooltip_text(Some(tooltip));
    button.set_has_frame(false);
    button.set_focusable(false);

    (button, image)
}

fn corner_icon_button(
    icon_name: &str,
    tooltip: &str,
    halign: Align,
    valign: Align,
) -> (Button, gtk4::Image) {
    let (button, image) = icon_button(icon_name, tooltip);
    button.add_css_class("preview-corner-btn");
    button.set_halign(halign);
    button.set_valign(valign);
    if halign == Align::Start {
        button.set_margin_start(PREVIEW_CORNER_MARGIN);
    } else if halign == Align::End {
        button.set_margin_end(PREVIEW_CORNER_MARGIN);
    }
    if valign == Align::Start {
        button.set_margin_top(PREVIEW_CORNER_MARGIN);
    } else if valign == Align::End {
        button.set_margin_bottom(PREVIEW_CORNER_MARGIN);
    }
    (button, image)
}

fn copy_pill_button(label: &str) -> Button {
    let button = Button::with_label(label);
    button.set_tooltip_text(Some(label));
    button.set_has_frame(false);
    button.set_focusable(false);
    button.set_halign(Align::Center);
    button.set_valign(Align::Center);
    button.add_css_class("preview-copy-btn");
    button
}

/// "Save" opens a file chooser, so the tooltip names the destination it picks.
fn save_pill_button(label: &str) -> Button {
    let button = copy_pill_button(label);
    button.set_tooltip_text(Some(&t("Select screenshot save location")));
    button
}

fn file_uri(path: &Path) -> Result<String, CapturePreviewError> {
    url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .map_err(|_| CapturePreviewError::InvalidPath)
}

/// The drag payload for a capture: its file URI as both a URI list and text.
fn drag_content_provider(uri: &str) -> gdk::ContentProvider {
    let uri_provider = gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from_owned(format!("{uri}\r\n").into_bytes()),
    );
    let text_provider = gdk::ContentProvider::for_value(&glib::Value::from(uri));
    let card_provider =
        gdk::ContentProvider::for_bytes(CARD_DRAG_MIME, &glib::Bytes::from_static(b"card"));
    gdk::ContentProvider::new_union(&[uri_provider, text_provider, card_provider])
}

/// A card drag is offered with this type so a sibling card can recognise it.
/// GDK's own local marker only reaches a drag inside one process.
const CARD_DRAG_MIME: &str = "application/x-apexshot-quick-access";

/// A drag starts over the card, so the card is a drop destination for its own
/// drag too, and a stacked card is one for a sibling's drag that passes over it.
/// A refusal sent late, after the pointer has entered another window, still
/// reaches the drag and clears that window's acceptance; a target that accepts
/// only on enter then loses the drop. Accepting a card's own drag keeps those
/// replies in agreement, and the drop itself is still refused.
fn own_drag_drop_target() -> DropTargetAsync {
    let target = DropTargetAsync::new(
        Some(gdk::ContentFormats::new(&["text/uri-list", CARD_DRAG_MIME])),
        gdk::DragAction::COPY,
    );
    target.connect_accept(|_, drop| {
        drop.drag().is_some() || drop.formats().contain_mime_type(CARD_DRAG_MIME)
    });
    target.connect_drag_enter(|_, _, _, _| gdk::DragAction::COPY);
    target.connect_drag_motion(|_, _, _, _| gdk::DragAction::COPY);
    target.connect_drop(|_, _, _, _| false);
    target
}

fn copy_screenshot_to_clipboard(path: &Path) -> Result<(), CapturePreviewError> {
    // Live Settings value: the user may change the clipboard mode while the
    // preview is open.
    let config = load_config().sanitized();
    let mode = crate::utils::clipboard::ScreenshotClipboardMode::from_config_value(
        &config.adv_clipboard_mode,
    );
    let mode = if crate::capture::unsaved::UnsavedCaptureStore::app_owned().owns(path) {
        mode.for_unsaved_capture()
    } else {
        mode
    };
    crate::utils::clipboard::copy_screenshot_with_mode(path, mode).map_err(|e| {
        if e.contains("not found") {
            CapturePreviewError::ClipboardToolNotFound
        } else {
            CapturePreviewError::ClipboardCommandFailed
        }
    })
}

/// Compute the card's input region in surface-local coordinates.
///
/// `Widget::allocation()` is parent-relative and can miss window chrome / overlay
/// offsets. On KDE Wayland that produced a region that did not cover the visible
/// card, so pointer events passed through (no drag, no toolbar clicks).
fn card_input_region_rect(window: &Window, card: &Overlay) -> Option<(i32, i32, i32, i32)> {
    let bounds = card.compute_bounds(window)?;
    let x = bounds.x().floor() as i32;
    let y = bounds.y().floor() as i32;
    let width = bounds.width().ceil() as i32;
    let height = bounds.height().ceil() as i32;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some((x, y, width, height))
}

/// Restrict pointer hit-testing to the preview card on full-surface fallback
/// windows, or make the surface click-through with an empty region while the
/// card is suspended. Returns `true` when the region was applied to a live
/// surface.
fn apply_card_input_region(window: &Window, region: Option<(i32, i32, i32, i32)>) -> bool {
    let Some(surface) = window.surface() else {
        return false;
    };

    let input_region = match region {
        Some((x, y, width, height)) => {
            let region_rect = gtk4::cairo::RectangleInt::new(x, y, width, height);
            gtk4::cairo::Region::create_rectangle(&region_rect)
        }
        None => gtk4::cairo::Region::create(),
    };
    surface.set_input_region(&input_region);
    // On Wayland GDK only sends a new input region with the next surface
    // commit. The card is static once laid out, so without a redraw the
    // region stays at whatever the first frame carried (a 2x2 box before the
    // card is allocated) and the preview is click-through. Only a changed
    // region reaches here, so this cannot loop.
    window.queue_draw();
    true
}

fn install_fallback_input_region_tracking(
    window: &Window,
    card: &Overlay,
    suspended: Rc<Cell<bool>>,
) -> Rc<dyn Fn()> {
    let window_weak = window.downgrade();
    let card_weak = card.downgrade();
    let last_region = Rc::new(RefCell::new(None::<Option<(i32, i32, i32, i32)>>));

    let reapply_region: Rc<dyn Fn()> = Rc::new({
        let window_weak = window_weak.clone();
        let card_weak = card_weak.clone();
        let last_region = last_region.clone();
        let suspended = suspended.clone();
        move || {
            let (Some(window), Some(card)) = (window_weak.upgrade(), card_weak.upgrade()) else {
                return;
            };

            // A suspended card has no hit area at all, so clicks land on
            // whatever is behind the invisible surface.
            let next_region = if suspended.get() {
                None
            } else {
                let Some(region) = card_input_region_rect(&window, &card) else {
                    return;
                };
                Some(region)
            };

            if last_region.borrow().as_ref() == Some(&next_region) {
                return;
            }

            // Only cache the region after a successful apply. Caching before the
            // GdkSurface exists would permanently skip reapplication.
            if apply_card_input_region(&window, next_region) {
                *last_region.borrow_mut() = Some(next_region);
            }
        }
    });

    window.connect_map({
        let reapply_region = reapply_region.clone();
        move |_| {
            let reapply_region = reapply_region.clone();
            glib::idle_add_local_once(move || reapply_region());
        }
    });

    card.add_tick_callback({
        let reapply_region = reapply_region.clone();
        move |_, _| {
            reapply_region();
            ControlFlow::Continue
        }
    });

    glib::timeout_add_local(Duration::from_millis(250), {
        let reapply_region = reapply_region.clone();
        move || {
            if window_weak.upgrade().is_none() || card_weak.upgrade().is_none() {
                return ControlFlow::Break;
            }

            reapply_region();
            ControlFlow::Continue
        }
    });

    reapply_region
}

fn is_non_x11_surface_error(err: &str) -> bool {
    err.contains("surface is not X11")
}

fn request_x11_always_on_top(window: &Window, enabled: bool) -> Result<(), String> {
    let surface = window
        .surface()
        .ok_or_else(|| "missing GTK surface".to_string())?;

    let x11_surface = surface
        .downcast::<X11Surface>()
        .map_err(|_| "surface is not X11 (compositor does not expose X11 backend)".to_string())?;

    let xid = u32::try_from(x11_surface.xid())
        .map_err(|_| "X11 window id is out of range for xproto window type".to_string())?;
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn
        .setup()
        .roots
        .get(screen_num)
        .map(|screen| screen.root)
        .ok_or_else(|| "missing X11 root window".to_string())?;

    let net_wm_state = intern_atom(&conn, b"_NET_WM_STATE")?;
    let net_wm_state_above = intern_atom(&conn, b"_NET_WM_STATE_ABOVE")?;
    let net_wm_state_sticky = intern_atom(&conn, b"_NET_WM_STATE_STICKY")?;
    let action = if enabled { 1 } else { 0 };

    send_net_wm_state_client_message(
        &conn,
        root,
        xid,
        net_wm_state,
        action,
        net_wm_state_above,
        0,
    )?;
    send_net_wm_state_client_message(
        &conn,
        root,
        xid,
        net_wm_state,
        action,
        net_wm_state_sticky,
        0,
    )?;

    if enabled {
        conn.configure_window(
            xid,
            &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
        )
        .map_err(|e| e.to_string())?;
    }

    conn.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn intern_atom<C: Connection>(conn: &C, atom_name: &[u8]) -> Result<u32, String> {
    conn.intern_atom(false, atom_name)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())
        .map(|reply| reply.atom)
}

fn send_net_wm_state_client_message<C: Connection>(
    conn: &C,
    root: xproto::Window,
    window: xproto::Window,
    net_wm_state_atom: u32,
    action: u32,
    first_property: u32,
    second_property: u32,
) -> Result<(), String> {
    let client_message = xproto::ClientMessageEvent::new(
        32,
        window,
        net_wm_state_atom,
        [action, first_property, second_property, 1, 0],
    );

    conn.send_event(
        false,
        root,
        xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY,
        client_message,
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

fn build_preview_area(
    path: PathBuf,
    preview_width: i32,
    preview_height: i32,
    startup: Instant,
    probe: PreviewStartupProbe,
) -> DrawingArea {
    probe.log("build-preview-area-enter");
    let area = DrawingArea::new();
    probe.log("after-drawing-area-new");
    area.set_size_request(preview_width, preview_height);
    area.set_hexpand(false);
    area.set_vexpand(false);
    area.set_can_target(true);

    let texture = Rc::new(RefCell::new(None::<gdk::Texture>));
    let texture_draw = texture.clone();
    area.set_draw_func(move |_area, cr, width, height| {
        let texture_ref = texture_draw.borrow();
        let Some(tex) = texture_ref.as_ref() else {
            return;
        };
        let tw = tex.width() as f64;
        let th = tex.height() as f64;
        if tw <= 0.0 || th <= 0.0 {
            return;
        }

        // Use max to ensure the image covers the area (cropping the excess)
        let scale = (width as f64 / tw).max(height as f64 / th);
        let sw = tw * scale;
        let sh = th * scale;
        let ox = (width as f64 - sw) / 2.0;
        let oy = (height as f64 - sh) / 2.0;

        let snapshot = gtk4::Snapshot::new();
        // Clip to drawing area bounds to hide cropped overflow
        snapshot.push_clip(&gtk4::graphene::Rect::new(
            0.0,
            0.0,
            width as f32,
            height as f32,
        ));
        snapshot.translate(&gtk4::graphene::Point::new(ox as f32, oy as f32));
        tex.snapshot(&snapshot, sw, sh);
        snapshot.pop();
        if let Some(node) = snapshot.to_node() {
            node.draw(cr);
        }
    });

    // Decode the screenshot on a background thread so the preview card can
    // appear immediately without blocking the GTK main loop on PNG decode.
    let (tx, rx) = std::sync::mpsc::channel::<Option<(Vec<u8>, i32, i32)>>();
    let path_decode = path.clone();
    std::thread::spawn(move || {
        let decoded = image::open(&path_decode)
            .map(|img| {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                (rgba.into_raw(), w as i32, h as i32)
            })
            .ok();
        if decoded.is_none() {
            eprintln!(
                "Preview thumbnail warning: failed to decode screenshot at {}",
                path_decode.display()
            );
        }
        let _ = tx.send(decoded);
    });

    let area_weak = area.downgrade();
    let texture_main = texture.clone();
    let path_fallback = path.clone();
    let probe_async = probe.clone();
    glib::timeout_add_local(Duration::from_millis(4), move || {
        match rx.try_recv() {
            Ok(Some((data, width, height))) => {
                let stride = width.saturating_mul(4);
                let bytes = gtk4::glib::Bytes::from_owned(data);
                let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
                    &bytes,
                    gtk4::gdk_pixbuf::Colorspace::Rgb,
                    true,
                    8,
                    width,
                    height,
                    stride,
                );
                *texture_main.borrow_mut() = Some(gdk::Texture::for_pixbuf(&pixbuf));
                if let Some(area) = area_weak.upgrade() {
                    area.queue_draw();
                }
                probe_async.log("async-texture-ready");
                if probe_async.enabled {
                    eprintln!(
                        "[preview] async texture ready at {}ms for {}",
                        startup.elapsed().as_millis(),
                        path_fallback.display()
                    );
                }
                ControlFlow::Break
            }
            Ok(None) => {
                // Background decode failed – fall back to the synchronous
                // gdk-pixbuf loader on the main thread so the preview is
                // never empty if the worker thread choked.
                *texture_main.borrow_mut() = preview_texture(&path_fallback);
                if let Some(area) = area_weak.upgrade() {
                    area.queue_draw();
                }
                probe_async.log("fallback-texture-ready");
                if probe_async.enabled {
                    eprintln!(
                        "[preview] fallback texture ready at {}ms for {}",
                        startup.elapsed().as_millis(),
                        path_fallback.display()
                    );
                }
                ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        }
    });

    area
}

fn preview_texture(path: &Path) -> Option<gdk::Texture> {
    // Synchronous fallback used only if the background decoder thread fails.
    let preview_pixbuf = match gtk4::gdk_pixbuf::Pixbuf::from_file(path) {
        Ok(pixbuf) => pixbuf,
        Err(err) => {
            eprintln!(
                "Preview thumbnail warning: failed to read screenshot for overlay ({}).",
                err
            );
            return None;
        }
    };

    Some(gdk::Texture::for_pixbuf(&preview_pixbuf))
}

fn configure_window_positioning(
    window: &Window,
    side: PreviewSide,
    _preview_width: i32,
    target_display: Option<CaptureDisplay>,
) -> bool {
    if std::env::var_os(PREVIEW_DISABLE_LAYER_SHELL_ENV).is_some() {
        return false;
    }

    // GNOME Shell does not expose layer-shell surfaces as MetaWindows, so the
    // helper extension cannot `make_above()` them. Stay on the regular-window
    // fallback and let `TrackedWindowOpened` keep the preview on top.
    if is_gnome_wayland_session() {
        return false;
    }

    // Use the same layer-shell setup on compositors that support it
    // (KDE Plasma 6+, wlroots, …). Ubuntu/GNOME stays on the extension path
    // above. The Fedora bug was a KDE-only early-return that forced a
    // full-screen fallback + input-region instead; that return is
    // intentionally gone so KDE joins this proven path.
    if gtk4_layer_shell::is_supported() {
        window.init_layer_shell();
        window.set_namespace(Some("apexshot-capture-preview"));
        window.set_layer(Layer::Overlay);
        if let (Some(target), Some(display)) = (target_display, gdk::Display::default()) {
            let monitors = display.monitors();
            for index in 0..monitors.n_items() {
                let Some(object) = monitors.item(index) else {
                    continue;
                };
                let Ok(monitor) = object.downcast::<gdk::Monitor>() else {
                    continue;
                };
                let geometry = monitor.geometry();
                if geometry.x() == target.x && geometry.y() == target.y {
                    window.set_monitor(Some(&monitor));
                    break;
                }
            }
        }

        window.set_anchor(Edge::Left, side == PreviewSide::Left);
        window.set_anchor(Edge::Right, side == PreviewSide::Right);
        window.set_anchor(Edge::Top, false);
        window.set_anchor(Edge::Bottom, true);

        // The screenshot preview is a transient floating card, not a panel.
        // Do not reserve compositor-managed edge space for it, otherwise some
        // desktops may treat the reserved strip as owned by the preview and
        // block clicks on windows behind it.
        window.set_exclusive_zone(0);
        window.set_margin(
            Edge::Left,
            if side == PreviewSide::Left {
                PREVIEW_EDGE_MARGIN
            } else {
                0
            },
        );
        window.set_margin(
            Edge::Right,
            if side == PreviewSide::Right {
                PREVIEW_EDGE_MARGIN
            } else {
                0
            },
        );
        window.set_margin(Edge::Top, 0);
        window.set_margin(
            Edge::Bottom,
            PREVIEW_EDGE_MARGIN + PREVIEW_BOTTOM_SAFE_OFFSET,
        );

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        return true;
    }

    false
}

fn dismiss_preview_window(window: &Window, action: PreviewDismissAction) {
    match action {
        // The preview is a standalone transient window; "Hide" currently maps to
        // the same lifecycle as close because there is no background controller
        // that can restore a hidden preview later.
        PreviewDismissAction::Close | PreviewDismissAction::Hide => window.close(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_dimensions_keep_current_size_at_midpoint() {
        assert_eq!(preview_dimensions(1.0), (PREVIEW_WIDTH, PREVIEW_HEIGHT));
    }

    #[test]
    fn preview_side_resolves_left_and_right() {
        assert_eq!(preview_side("Left"), PreviewSide::Left);
        assert_eq!(preview_side("Right"), PreviewSide::Right);
        assert_eq!(preview_side("Top"), PreviewSide::Left);
    }

    #[test]
    fn preview_message_reads_the_final_path() {
        assert_eq!(
            parse_preview_message("path\t/tmp/Capture.png\n"),
            Some((PathBuf::from("/tmp/Capture.png"), true))
        );
        assert_eq!(
            parse_preview_message("path\t/tmp/Capture.png\r\n"),
            Some((PathBuf::from("/tmp/Capture.png"), true))
        );
    }

    #[test]
    fn preview_message_reads_an_interim_path_as_renameable() {
        assert_eq!(
            parse_preview_message("path-interim\t/tmp/Capture.png\n"),
            Some((PathBuf::from("/tmp/Capture.png"), false))
        );
        assert_eq!(
            parse_preview_message("path-interim\t/tmp/Capture.png\r\n"),
            Some((PathBuf::from("/tmp/Capture.png"), false))
        );
    }

    #[test]
    fn preview_message_keeps_the_rest_of_the_path_intact() {
        assert_eq!(
            parse_preview_message("path\t/tmp/with\ttab.png\n"),
            Some((PathBuf::from("/tmp/with\ttab.png"), true))
        );
    }

    #[test]
    fn preview_message_ignores_other_lines_and_empty_paths() {
        assert_eq!(parse_preview_message("path\t"), None);
        assert_eq!(parse_preview_message("path\t\n"), None);
        assert_eq!(parse_preview_message("path-interim\t"), None);
        assert_eq!(parse_preview_message("apexshot-preview:used\n"), None);
        assert_eq!(parse_preview_message("path /tmp/a.png\n"), None);
        assert_eq!(parse_preview_message(""), None);
    }

    #[test]
    fn preview_input_reads_every_daemon_message() {
        assert_eq!(
            parse_preview_input("path\t/tmp/Capture.png\n"),
            Some(PreviewInput::Path {
                path: PathBuf::from("/tmp/Capture.png"),
                is_final: true,
            })
        );
        assert_eq!(
            parse_preview_input("path-interim\t/tmp/Capture.png\n"),
            Some(PreviewInput::Path {
                path: PathBuf::from("/tmp/Capture.png"),
                is_final: false,
            })
        );
        assert_eq!(
            parse_preview_input("slot\t0\n"),
            Some(PreviewInput::Slot(0))
        );
        assert_eq!(
            parse_preview_input("slot\t3\r\n"),
            Some(PreviewInput::Slot(3))
        );
        assert_eq!(
            parse_preview_input("suspend\n"),
            Some(PreviewInput::Suspend)
        );
        assert_eq!(parse_preview_input("resume\n"), Some(PreviewInput::Resume));
        assert_eq!(
            parse_preview_input("dismiss\n"),
            Some(PreviewInput::Dismiss)
        );
    }

    #[test]
    fn the_daemon_notice_reply_needs_its_signal_and_flag() {
        assert_eq!(parse_upload_notice_reply("upload-notice\t1"), Some(true));
        assert_eq!(
            parse_upload_notice_reply("upload-notice\t0\r\n"),
            Some(false)
        );
        assert_eq!(parse_upload_notice_reply("upload-notice\n"), None);
        assert_eq!(parse_upload_notice_reply("upload-notice"), None);
        assert_eq!(parse_upload_notice_reply("upload-notice\t2"), None);
        assert_eq!(parse_upload_notice_reply("upload-notice\ttrue"), None);
        assert_eq!(parse_upload_notice_reply("suspend\n"), None);
        assert_eq!(parse_upload_notice_reply("slot\t1"), None);
        assert_eq!(
            parse_upload_notice_reply("apexshot-preview:upload-notice\t1"),
            None
        );
    }

    #[test]
    fn preview_input_ignores_garbage() {
        assert_eq!(parse_preview_input(""), None);
        assert_eq!(parse_preview_input("slot\t"), None);
        assert_eq!(parse_preview_input("slot\tabc"), None);
        assert_eq!(parse_preview_input("slot -1"), None);
        assert_eq!(parse_preview_input("suspend please"), None);
        assert_eq!(parse_preview_input("apexshot-preview:used\n"), None);
        assert_eq!(parse_preview_input("path /tmp/a.png\n"), None);
    }

    #[test]
    fn card_slot_height_matches_the_laid_out_card() {
        // 135px image + 5px inset on each side + 10px shadow room on each side.
        assert_eq!(preview_card_slot_height(1.0), 165);
        assert_eq!(
            preview_card_slot_height(1.0),
            preview_dimensions(1.0).1 + preview_chrome_padding()
        );
        assert_eq!(
            preview_card_slot_height(2.0),
            270 + preview_chrome_padding()
        );
    }

    #[test]
    fn cards_fitting_respects_margins_and_keeps_one_slot() {
        let slot = preview_card_slot_height(1.0);
        // 1080 - (24 + 80) - 24 = 952, which holds five 165px slots.
        assert_eq!(preview_cards_fitting(1080, slot), 5);
        assert_eq!(preview_cards_fitting(720, slot), 3);
        assert_eq!(preview_cards_fitting(200, slot), 1);
        assert_eq!(preview_cards_fitting(0, slot), 1);
        assert_eq!(preview_cards_fitting(1080, 0), 1);
    }

    #[test]
    fn rounded_rect_rows_clip_the_card_outline() {
        assert_eq!(rounded_rect_rows(40, 30, 0), vec![(0, 0, 40, 30)]);

        let rows = rounded_rect_rows(40, 30, 4);
        assert_eq!(
            rows.len(),
            4 * 2 + 1,
            "two corner bands and one straight middle band"
        );
        assert_eq!(
            rows[0],
            (4, 0, 32, 1),
            "the top row starts at the full radius"
        );
        assert_eq!(
            rows.last().copied(),
            Some((4, 29, 32, 1)),
            "the bottom row mirrors the top one"
        );
        assert_eq!(
            rows[4],
            (0, 4, 40, 22),
            "the middle band spans the full width"
        );
        for row in &rows {
            assert!(row.2 > 0 && row.2 <= 40, "every row stays inside the rect");
        }

        let clamped = rounded_rect_rows(10, 6, 100);
        assert_eq!(
            clamped.len(),
            6,
            "the radius clamps to half the smaller side"
        );
        assert_eq!(clamped[0], (3, 0, 4, 1));

        assert!(rounded_rect_rows(0, 10, 4).is_empty());
        assert!(rounded_rect_rows(10, 0, 4).is_empty());
    }

    #[test]
    fn preview_extension_signals_are_emitted_without_layer_shell() {
        assert!(should_emit_extension_events(false));
        assert!(!should_emit_extension_events(true));
    }

    #[test]
    fn preview_skips_layer_shell_on_gnome_wayland() {
        assert!(is_gnome_wayland_session_from_env(
            Some("wayland-0"),
            Some("ubuntu:GNOME"),
            Some("ubuntu"),
        ));
        assert!(is_gnome_wayland_session_from_env(
            Some("wayland-0"),
            Some("GNOME"),
            Some("gnome"),
        ));
        assert!(!is_gnome_wayland_session_from_env(
            Some("wayland-0"),
            Some("KDE"),
            Some("plasma"),
        ));
        assert!(!is_gnome_wayland_session_from_env(
            None,
            Some("ubuntu:GNOME"),
            Some("ubuntu"),
        ));
    }

    #[test]
    fn preview_starts_pinned_when_auto_close_is_disabled() {
        assert!(initial_preview_pinned(false));
        assert!(!initial_preview_pinned(true));
    }

    #[test]
    fn close_after_upload_follows_checkbox_literally() {
        // Upload dismiss is gated only on the setting (not pin state).
        assert!(should_close_preview_after_upload(true));
        assert!(!should_close_preview_after_upload(false));
    }

    #[test]
    fn preview_overlay_uses_framed_card_with_corner_actions_and_copy_pill() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("preview-corner-btn")
                && production.contains("preview-copy-btn")
                && production.contains("preview-close-btn")
                && production.contains("corner_icon_button")
                && production.contains("copy_pill_button")
                && production.contains("PENCIL_SYMBOLIC")
                && production.contains("card.add_overlay(&edit_btn);")
                && production.contains("ARROW_EXPORT_UP_REGULAR")
                && production.contains("copy_screenshot_to_clipboard")
                && !production.contains("preview-tools")
                && !production.contains("preview-close-label"),
            "quick-access overlay must be a framed screenshot with corner actions and a Copy pill"
        );
    }

    #[test]
    fn preview_card_offers_save_as_next_to_copy_and_pauses_auto_close() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("save_pill_button")
                && production.contains("save_dialog::show_save_dialog")
                && production.contains("for_unsaved_capture")
                && production.contains("if save_dialog_open_click.get()")
                && production.contains("if save_dialog_open_timeout.get()"),
            "the Quick Access card must offer Save as… regardless of auto-save, \
             open at most one chooser and hold the auto-close countdown"
        );
    }

    #[test]
    fn preview_chrome_includes_frame_inset_and_shadow_pad() {
        assert_eq!(
            preview_chrome_padding(),
            PREVIEW_FRAME_INSET * 2 + PREVIEW_SHADOW_PAD * 2
        );
    }

    #[test]
    fn preview_gnome_path_skips_layer_shell_and_announces_the_window() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("if is_gnome_wayland_session()")
                && production.contains("return false;")
                && production.contains("emit_tracked_window_opened")
                && production.contains("should_emit_extension_events(layer_shell_active)"),
            "GNOME preview must skip layer-shell and announce the window to the helper extension"
        );
    }

    #[test]
    fn gnome_preview_registration_does_not_require_monitor_metadata_or_pinning() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("register_gnome_preview(target_display);"));
        let registration = production
            .split("fn register_gnome_preview(")
            .nth(1)
            .unwrap();
        assert!(
            registration.find("\"RegisterQuickAccessV2\"").unwrap()
                < registration.find("let Some(display) = display").unwrap()
        );
        let companion = include_str!("../../gnome-extension/shell-overlay.js");
        assert!(companion.contains("<method name=\"RegisterQuickAccessV2\">"));
        assert!(
            companion.contains("this._positionQuickAccess(appId, windowTitle, pid, null, null)")
        );
        let placement = companion
            .split("_positionQuickAccess(appId, windowTitle, pid, monitorX, monitorY) {")
            .nth(1)
            .unwrap();
        assert!(
            placement.find("registerCaptureUiWindow(window)").unwrap()
                < placement
                    .find("if (monitorX === null || monitorY === null)")
                    .unwrap()
        );
    }

    #[test]
    fn pin_owns_always_on_top_and_unpin_releases_it() {
        assert!(preview_should_stay_on_top(true));
        assert!(!preview_should_stay_on_top(false));

        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("apply_preview_stacking")
                && production.contains("emit_tracked_window_closed(preview_id)")
                && production.contains("request_x11_always_on_top(window, stay_on_top)")
                && production.contains("preview_should_stay_on_top(now_pinned)")
                && production.contains("preview_should_stay_on_top(pinned_watchdog.load"),
            "pin must raise the preview; unpin must drop always-on-top without touching other tracked windows"
        );
    }

    #[test]
    fn fallback_preview_window_gives_up_maximization() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("keep_fallback_window_unmaximized(&window);"),
            "the fallback surface must stop the compositor keeping it maximized"
        );
        let helper = production
            .split("fn keep_fallback_window_unmaximized(")
            .nth(1)
            .unwrap();
        assert!(
            helper.contains("connect_maximized_notify")
                && helper.contains("is_maximized()")
                && helper.contains("unmaximize()"),
            "a maximized window ignores always-on-top, so the card must unmaximize at once"
        );
    }

    #[test]
    fn preview_button_css_has_no_drop_shadow() {
        let source = include_str!("preview_overlay.rs");
        let css = source
            .split("button.preview-corner-btn {")
            .nth(1)
            .and_then(|rest| rest.split("button.preview-copy-btn:focus-visible").next())
            .unwrap_or("");
        assert!(
            css.contains("box-shadow: none") && !css.contains("box-shadow: 0"),
            "corner and copy buttons must not paint a drop shadow"
        );
    }

    #[test]
    fn upload_state_rejects_a_second_start_and_returns_to_idle() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        assert_eq!(state.phase.get(), PreviewUploadPhase::Uploading);
        assert!(
            state.begin().is_none(),
            "a second click must not start another upload"
        );
        assert!(state.transition(generation, PreviewUploadPhase::Done));
        assert!(
            !state.transition(generation, PreviewUploadPhase::Failed),
            "a result is shown once"
        );
        assert!(state.settle(generation));
        assert!(state.is_idle());
        assert!(state.begin().is_some(), "the card is retryable");
    }

    #[test]
    fn a_cancelled_upload_ignores_its_late_result() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        assert!(state.cancel());
        assert!(state.is_idle());
        assert!(!state.is_current(generation));
        assert!(
            !state.transition(generation, PreviewUploadPhase::Done),
            "a completion that raced the cancel must not report success"
        );
        assert!(!state.settle(generation));
        assert!(!state.cancel(), "nothing is left to cancel");
    }

    #[test]
    fn cancelling_kills_the_supervised_child() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        let child = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let child_slot = Rc::new(RefCell::new(Some(child)));
        state.supervise(generation, child_slot.clone());
        assert!(state.cancel());
        assert!(
            child_slot.borrow().is_none(),
            "cancel must take the child so it is killed and reaped"
        );
    }

    #[test]
    fn a_finished_upload_is_settled_before_the_card_restores() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        assert!(state.transition(generation, PreviewUploadPhase::Failed));
        assert!(
            !state.cancel(),
            "closing after a result must not kill the child that is finishing its heads-up"
        );
        assert!(state.settle(generation));
        assert!(state.is_idle());
    }

    #[test]
    fn the_upload_progress_bar_can_shrink_beside_the_cancel() {
        let source = include_str!("preview_overlay.rs");
        for selector in [
            "progressbar.preview-upload-progress {",
            "progressbar.preview-upload-progress trough {",
            "progressbar.preview-upload-progress progress {",
        ] {
            let block = source
                .split(selector)
                .nth(1)
                .and_then(|rest| rest.split('}').next())
                .unwrap_or("");
            assert!(
                block.contains("min-width: 0"),
                "{selector} must clear GTK's large progressbar minimum width"
            );
        }
        for selector in [
            "progressbar.preview-upload-progress trough {",
            "progressbar.preview-upload-progress progress {",
        ] {
            let block = source
                .split(selector)
                .nth(1)
                .and_then(|rest| rest.split('}').next())
                .unwrap_or("");
            assert!(
                block.contains("border: none")
                    && block.contains("background-image: none")
                    && block.contains("box-shadow: none"),
                "{selector} must not inherit the desktop theme's coloured border"
            );
        }
    }

    #[test]
    fn the_upload_buttons_suppress_the_theme_focus_ring() {
        let source = include_str!("preview_overlay.rs");
        for selector in [
            "button.preview-upload-action:focus {",
            "button.preview-upload-x:focus {",
        ] {
            let block = source
                .split(selector)
                .nth(1)
                .and_then(|rest| rest.split('}').next())
                .unwrap_or("");
            assert!(
                block.contains("outline: none") && block.contains("box-shadow: none"),
                "{selector} must suppress the desktop theme's focus outline"
            );
        }
    }

    const PREVIEW_UPLOAD_CANCEL: i32 = 30;

    #[test]
    fn the_upload_row_fits_the_frame_at_every_overlay_scale() {
        for scale in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
            let (width, _) = preview_dimensions(scale);
            let bar = width
                - PREVIEW_UPLOAD_BAR_INSET
                - PREVIEW_UPLOAD_BAR_GAP
                - PREVIEW_UPLOAD_CANCEL
                - PREVIEW_CORNER_MARGIN;
            assert!(bar > 0, "scale {scale} leaves no room for the bar");
            assert_eq!(
                PREVIEW_UPLOAD_BAR_INSET
                    + bar
                    + PREVIEW_UPLOAD_BAR_GAP
                    + PREVIEW_UPLOAD_CANCEL
                    + PREVIEW_CORNER_MARGIN,
                width,
                "the cancel and its margin must stay inside the frame at scale {scale}"
            );
        }
    }

    #[test]
    fn upload_progress_fraction_is_clamped() {
        assert_eq!(preview_upload_fraction(0, 0), 0.0);
        assert_eq!(preview_upload_fraction(1, 4), 0.25);
        assert_eq!(preview_upload_fraction(4, 4), 1.0);
        assert_eq!(preview_upload_fraction(9, 4), 1.0);
    }

    #[test]
    fn upload_card_states_show_only_the_brief_result() {
        let Some((uploading, accepted, completed, copy_failed, failure, restored)) =
            crate::test_support::with_gtk(|| {
                let ui = test_upload_ui();
                ui.show_uploading();
                let uploading = ui.dim.is_visible()
                    && ui.uploading.is_visible()
                    && !ui.terminal.is_visible()
                    && ui.bar.is_visible()
                    && ui.cancel.is_visible()
                    && !ui.actions.is_visible()
                    && !ui.upload.is_visible();
                ui.show_upload_complete(false);
                let accepted = ui.status.text().to_string() == t("Upload complete")
                    && ui.glyph.is_visible()
                    && ui.glyph.icon_name().as_deref()
                        == Some(crate::capture::editor::window::icon_names::custom::CHECK_SYMBOLIC)
                    && ui.terminal.is_visible()
                    && !ui.bar.is_visible()
                    && !ui.actions.is_visible()
                    && !ui.title.text().to_string().contains("http")
                    && !ui.status.text().to_string().contains("http");
                ui.show_upload_complete(true);
                let completed = accepted && ui.status.text().to_string() == t("Link copied");
                ui.show_copy_failed();
                let copy_failed = ui.status.text().to_string() == t("Copy failed")
                    && ui.glyph.icon_name().as_deref()
                        == Some(crate::capture::editor::window::icon_names::DISMISS_REGULAR)
                    && ui.terminal.is_visible()
                    && !ui.actions.is_visible();
                ui.show_failure();
                let failure = ui.status.text().to_string() == t("Upload failed")
                    && ui.glyph.icon_name().as_deref()
                        == Some(crate::capture::editor::window::icon_names::DISMISS_REGULAR)
                    && !ui.actions.is_visible();
                ui.restore();
                let restored = !ui.dim.is_visible()
                    && ui.uploading.get_visible()
                    && !ui.terminal.get_visible()
                    && !ui.actions.get_visible()
                    && ui.controls.iter().all(|control| control.get_visible())
                    && ui.upload.is_sensitive();
                (
                    uploading,
                    accepted,
                    completed,
                    copy_failed,
                    failure,
                    restored,
                )
            })
        else {
            return;
        };
        assert!(
            uploading,
            "the upload state must show progress and Cancel and hide the ordinary controls"
        );
        assert!(
            accepted,
            "an accepted upload shows the check glyph over a brief success status"
        );
        assert!(
            completed,
            "a verified copy states the link is on the clipboard"
        );
        assert!(
            copy_failed,
            "a failed copy turns the result into the X glyph and a brief failure status"
        );
        assert!(
            failure,
            "an upload failure shows the X glyph and a brief status"
        );
        assert!(restored, "the card must be usable again");
    }

    #[test]
    fn a_delivery_failure_offers_retry_and_close() {
        let Some((failed, retrying, focused)) = crate::test_support::with_gtk(|| {
            let ui = test_upload_ui();
            ui.show_delivery_failed();
            let failed = ui.status.text().to_string() == t("Copy failed")
                && ui.glyph.icon_name().as_deref()
                    == Some(crate::capture::editor::window::icon_names::DISMISS_REGULAR)
                && ui.actions.is_visible()
                && ui.retry.is_visible()
                && ui.retry.is_sensitive()
                && ui.close.is_visible()
                && ![&ui.title, &ui.status]
                    .iter()
                    .any(|label| label.text().contains("http"));
            let retry = ui.retry.clone().upcast::<gtk4::Widget>();
            let focused = upload_action_focused(&ui, Some(&retry));
            ui.show_delivering();
            let retrying =
                ui.actions.is_visible() && !ui.retry.is_sensitive() && ui.close.is_visible();
            (failed, retrying, focused)
        }) else {
            return;
        };
        assert!(
            failed,
            "an undelivered result keeps a generic status with retry and close"
        );
        assert!(
            retrying,
            "a retry keeps close available and disables a second click"
        );
        assert!(focused, "the delivery retry must receive Return/Space");
    }

    #[test]
    fn the_preview_keeps_results_and_delivery_actions_generic() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production.contains("upload_detail") && !production.contains("copy_retry"),
            "the card must not render a link or an old URL retry"
        );
        assert!(
            production.contains("show_delivery_failed")
                && production.contains("Button::with_label(&t(\"Copy link\"))")
                && production.contains("Button::with_label(&t(\"Close\"))"),
            "an undelivered result offers only generic retry and close actions"
        );
        assert!(
            production.contains("copy_link_notice::notify_result"),
            "the link belongs to the one result notification"
        );
        assert!(
            !production.contains("show_prompt_almost"),
            "near-limit usage belongs in the notification, not a separate card"
        );
    }

    fn test_upload_ui() -> PreviewUploadUi {
        let card = Overlay::new();
        let dim = Overlay::new();
        card.add_overlay(&dim);
        let uploading = GtkBox::new(Orientation::Vertical, 0);
        let terminal = GtkBox::new(Orientation::Vertical, 4);
        dim.add_overlay(&uploading);
        dim.add_overlay(&terminal);
        let close = Button::with_label("Close card");
        let pin = Button::with_label("Pin");
        let upload = Button::with_label("Upload");
        let edit = Button::with_label("Edit");
        let copy = Button::with_label("Copy");
        let save = Button::with_label("Save");
        let controls_row = GtkBox::new(Orientation::Horizontal, 6);
        for control in [&close, &pin, &upload, &edit, &copy, &save] {
            controls_row.append(control);
        }
        card.add_overlay(&controls_row);
        PreviewUploadUi {
            card,
            dim,
            uploading,
            terminal,
            glyph: gtk4::Image::new(),
            title: Label::new(None),
            status: Label::new(None),
            bar: ProgressBar::new(),
            cancel: Button::with_label("Cancel"),
            retry: Button::with_label("Copy link"),
            close: Button::with_label("Close"),
            actions: GtkBox::new(Orientation::Horizontal, 6),
            upload: upload.clone(),
            controls: Rc::new(vec![close, pin, upload, edit, copy, save]),
        }
    }

    #[test]
    fn a_visible_cancel_holds_the_activation_key() {
        let Some((visible, hidden)) = crate::test_support::with_gtk(|| {
            let ui = test_upload_ui();
            ui.show_uploading();
            let cancel = ui.cancel.clone().upcast::<gtk4::Widget>();
            let ordinary = ui.upload.clone().upcast::<gtk4::Widget>();
            (
                upload_action_focused(&ui, Some(&cancel)),
                upload_action_focused(&ui, Some(&ordinary)),
            )
        }) else {
            return;
        };
        assert!(visible, "the visible cancel X must receive Return/Space");
        assert!(
            !hidden,
            "a hidden ordinary control must not swallow the activation keys"
        );
    }

    #[test]
    fn uploading_hides_every_ordinary_card_control() {
        let Some((controls_visible, controls_hidden, only_cancel, dim_topmost)) =
            crate::test_support::with_gtk(|| {
                let ui = test_upload_ui();
                // A hint added above the dim must end up beneath it again once the
                // upload raises the dim over the card.
                let hint = Button::with_label("Hint");
                ui.card.add_overlay(&hint);
                let controls_visible = ui.controls.iter().all(|control| control.is_visible());
                ui.show_uploading();
                let controls_hidden = ui.controls.iter().all(|control| !control.is_visible());
                let only_cancel =
                    ui.cancel.is_visible() && !ui.terminal.is_visible() && !ui.actions.is_visible();
                let dim_widget = ui.dim.clone().upcast::<gtk4::Widget>();
                let dim_topmost = ui.card.last_child().is_some_and(|last| last == dim_widget);
                (controls_visible, controls_hidden, only_cancel, dim_topmost)
            })
        else {
            return;
        };
        assert!(
            controls_visible,
            "the ordinary controls start visible, so hiding them means something"
        );
        assert!(
            controls_hidden,
            "Uploading must hide Close, pin, edit, upload, Copy and Save"
        );
        assert!(
            only_cancel,
            "Uploading must show the progress bar and the cancel X only"
        );
        assert!(
            dim_topmost,
            "the dim must sit above hints and every ordinary control"
        );
    }

    #[test]
    fn activation_keys_reach_a_focused_upload_button() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let handler = production
            .split("key_controller.connect_key_pressed")
            .nth(1)
            .and_then(|rest| rest.split("window.add_controller(key_controller)").next())
            .unwrap_or("");
        assert!(
            handler.contains("focused_upload_action")
                && handler.contains("glib::Propagation::Proceed"),
            "the capture-phase handler must let a focused upload button activate"
        );
    }

    #[test]
    fn the_upload_card_supervises_a_cancellable_child_and_copies_durably() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("\"upload-internal\""));
        assert!(
            production.contains("child.kill()") && production.contains("child.wait()"),
            "cancellation must kill and reap the upload child"
        );
        assert!(
            production.contains("shutdown_preview_upload"),
            "close and destroy must take the child and an in-flight copy down"
        );
        assert!(
            production.contains("state.signal(false)"),
            "every exit must release the daemon's busy signal"
        );
        assert!(
            production.contains("copy_text_via_persistent_helper"),
            "the card copies through the helper that outlives it"
        );
        assert!(
            !production.contains("copy_text_to_gtk_clipboard"),
            "a GDK selection would die with the card"
        );
        assert!(
            !production.contains("upload_file_with_notifications"),
            "the card relies on its own result and notification path"
        );
    }

    #[test]
    fn stale_upload_events_never_touch_a_newer_upload() {
        let state = PreviewUploadState::new();
        let first = state.begin().expect("the card is idle");
        assert!(preview_upload_event_is_live(
            &state,
            first,
            PreviewUploadPhase::Uploading
        ));
        state.cancel();
        let second = state.begin().expect("the card is idle after a cancel");
        assert!(
            !preview_upload_event_is_live(&state, first, PreviewUploadPhase::Uploading),
            "a cancelled upload's queued progress must not move the new bar"
        );
        assert!(preview_upload_event_is_live(
            &state,
            second,
            PreviewUploadPhase::Uploading
        ));
        assert!(state.transition(second, PreviewUploadPhase::Done));
        assert!(
            !preview_upload_event_is_live(&state, first, PreviewUploadPhase::Done),
            "a cancelled upload's queued result must not reach the card"
        );
        assert!(preview_upload_event_is_live(
            &state,
            second,
            PreviewUploadPhase::Done
        ));
    }

    #[test]
    fn a_closed_uploads_copy_result_is_ignored() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        assert!(state.transition(generation, PreviewUploadPhase::Done));
        assert!(preview_upload_event_is_live(
            &state,
            generation,
            PreviewUploadPhase::Done
        ));
        shutdown_preview_upload(&state);
        assert!(
            !preview_upload_event_is_live(&state, generation, PreviewUploadPhase::Done),
            "a copy result must not touch a card that has closed"
        );
        assert!(state.is_idle());
    }

    #[test]
    fn closing_a_finished_upload_kills_its_child() {
        let state = PreviewUploadState::new();
        let generation = state.begin().expect("the card is idle");
        assert!(state.transition(generation, PreviewUploadPhase::Done));
        let child = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let child_slot = Rc::new(RefCell::new(Some(child)));
        state.supervise(generation, child_slot.clone());
        shutdown_preview_upload(&state);
        assert!(
            child_slot.borrow().is_none(),
            "a close after success must still kill and reap the child"
        );
    }

    #[test]
    fn auto_close_waits_for_an_upload_to_finish() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let timer = production
            .split("glib::timeout_add_seconds_local(1")
            .nth(1)
            .and_then(|rest| rest.split("let app_close = app.clone();").next())
            .unwrap_or("");
        assert!(
            timer.contains("upload_state_timeout.is_idle()"),
            "the auto-close countdown restarts while an upload shows its result"
        );
    }

    #[test]
    fn drags_stay_idle_while_the_card_uploads() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let prepare = production
            .split("drag_source.connect_prepare(")
            .nth(1)
            .and_then(|rest| rest.split("let drag_paintable").next())
            .unwrap_or("");
        assert!(
            prepare.contains("PreviewUploadPhase::Idle"),
            "a drag must not start during an upload"
        );
        let end = production
            .split("drag_source.connect_drag_end(")
            .nth(1)
            .and_then(|rest| rest.split("// Keep drag on the full card").next())
            .unwrap_or("");
        assert!(
            end.contains("PreviewUploadPhase::Idle"),
            "a late drag end must not dismiss an upload"
        );
    }

    #[test]
    fn the_card_accepts_its_own_drag_so_late_replies_cannot_cancel_a_drop() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("window.add_controller(own_drag_drop_target())"),
            "the card's window must take its own drag as a drop destination"
        );
        let target = production
            .split("fn own_drag_drop_target()")
            .nth(1)
            .and_then(|rest| rest.split("fn copy_screenshot_to_clipboard").next())
            .unwrap_or("");
        assert!(
            target.contains("drop.formats().contain_mime_type(CARD_DRAG_MIME)"),
            "every card in a stack must accept a sibling card's drag instead of refusing it"
        );
        let drop = target
            .split("connect_drop(")
            .nth(1)
            .and_then(|rest| rest.lines().next())
            .unwrap_or("");
        assert!(
            drop.trim_end().ends_with("false);"),
            "the card must refuse a drop so a release over it still cancels"
        );
    }

    #[test]
    fn the_upload_result_starts_the_copy_only_after_the_generation_is_accepted() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let done = production
            .split("UploadEvent::Done")
            .nth(1)
            .and_then(|rest| rest.split("UploadEvent::Failed").next())
            .unwrap_or("");
        let transition = done
            .find("state.transition(generation, PreviewUploadPhase::Done)")
            .expect("the done arm must claim the generation");
        let copy = done
            .find("start_preview_upload_delivery(")
            .expect("the done arm must hand the link to the delivery worker");
        assert!(
            transition < copy,
            "an accepted result must be claimed before any clipboard work"
        );
        assert!(
            !done.contains("copy_text"),
            "the upload arm itself must never touch the clipboard"
        );
        assert!(
            !done.contains("copy_link_notice::notify_result"),
            "the result notification waits for the verified copy outcome"
        );
    }

    #[test]
    fn the_delivery_worker_keeps_gtk_free_and_blocks_auto_close_when_undelivered() {
        let source = include_str!("preview_overlay.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let delivery = production
            .split("fn start_preview_upload_delivery(")
            .nth(1)
            .and_then(|rest| rest.split("fn upload_action_focused").next())
            .unwrap_or("");
        assert!(
            delivery.contains("ui.show_copy_failed()") && delivery.contains("show_delivery_failed"),
            "the outcome owns the brief result and the undelivered state"
        );
        assert_eq!(
            delivery.matches("finish_preview_upload(").count(),
            1,
            "one settle path serves a safe delivery"
        );
        assert!(
            delivery.contains("should_close_preview_after_upload"),
            "close-after-upload still follows the setting"
        );
        let notify = delivery
            .find("notify_result(")
            .expect("the delivery worker posts the one notification");
        let settle = delivery
            .find("finish_preview_upload(")
            .expect("a safe delivery settles the card");
        assert!(
            notify < settle,
            "the notification is attempted before the close timer starts"
        );
        let unsafe_branch = delivery
            .split("if !outcome.safe() {")
            .nth(1)
            .and_then(|rest| rest.split("return ControlFlow::Break;").next())
            .unwrap_or("");
        assert!(
            unsafe_branch.contains("show_delivery_failed"),
            "both deliveries failing keeps the retry state visible"
        );
        assert!(
            !unsafe_branch.contains("finish_preview_upload"),
            "an undelivered link must never auto-close the card"
        );
        let worker = delivery
            .split("glib::timeout_add_local")
            .next()
            .unwrap_or("");
        let poll = delivery
            .split("glib::timeout_add_local")
            .nth(1)
            .unwrap_or("");
        assert!(
            worker.contains("copy_text_via_persistent_helper") && worker.contains("notify_result"),
            "the clipboard and D-Bus waits run on the delivery worker"
        );
        assert!(
            !poll.contains("copy_text_via_persistent_helper") && !poll.contains("notify_result"),
            "the GTK poll must never wait on the clipboard or D-Bus"
        );
        assert!(poll.contains("try_recv"));

        let retry = production
            .split("upload_ui.retry.connect_clicked")
            .nth(1)
            .and_then(|rest| rest.split("upload_ui.close.connect_clicked").next())
            .unwrap_or("");
        assert!(
            retry.contains("start_preview_upload_delivery(")
                && !retry.contains("copy_text_via_persistent_helper")
                && !retry.contains("notify_result"),
            "the retry action must start another worker, not block the click handler"
        );
        assert!(
            retry.contains("delivering.get()"),
            "a second click while retrying must be ignored"
        );
    }

    #[test]
    fn a_delivery_outcome_is_safe_when_either_path_succeeds() {
        assert!(DeliveryOutcome {
            copied: true,
            notified: false
        }
        .safe());
        assert!(DeliveryOutcome {
            copied: false,
            notified: true
        }
        .safe());
        assert!(!DeliveryOutcome {
            copied: false,
            notified: false
        }
        .safe());
    }
}
