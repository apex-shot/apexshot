use std::io::Write;
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::{
    capture::{
        save_capture, save_existing_png,
        unsaved::{UnsavedCaptureStore, UNSAVED_CAPTURE_MAX_AGE},
        ImageFormat, SaveConfig,
    },
    capture_overlay::{
        capture_area_file_via_cpp, capture_crosshair_file_via_cpp, capture_screen_file_via_cpp,
        capture_still_via_portal, is_launch_blocked_error, open_quick_capture_via_cpp,
        reserve_capture_session, user_facing_capture_failure_message, validate_capture_session,
        AreaCapturePathResult, CaptureDisplay, CaptureOverlayGuard,
    },
    cloud::copy_link_notice::UploadNotice,
    config::load_config,
    ocr::{extract_text, OcrConfig},
    recording::run_overlay_recording_request_with_gtk,
};
use anyhow::Context;

use super::*;

pub(super) fn screenshot_image_format(value: &str) -> ImageFormat {
    ImageFormat::from_setting(value)
}

pub(super) fn screenshot_save_config_from(app_config: &crate::config::AppConfig) -> SaveConfig {
    let mut save_config = SaveConfig::default()
        .with_format(screenshot_image_format(&app_config.screenshot_format))
        .with_cursor(app_config.screenshot_show_cursor);

    if !app_config.screenshot_export_location.is_empty() {
        save_config = save_config.with_output_dir(&app_config.screenshot_export_location);
    }

    save_config
}

/// One card as the stack decisions see it: identity for numbering, the display
/// it belongs to, and the two states that save it from dismissal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CardStackEntry {
    pub id: u64,
    pub display: Option<CaptureDisplay>,
    pub pinned: bool,
    pub uploading: bool,
}

/// Slot numbers for every card: the newest card of each display sits in the
/// bottom slot (0) and older cards stack above it. Displays never affect each
/// other.
pub(super) fn stack_slot_assignments(entries: &[CardStackEntry]) -> Vec<(u64, usize)> {
    let mut displays: Vec<Option<CaptureDisplay>> = Vec::new();
    for entry in entries {
        if !displays.contains(&entry.display) {
            displays.push(entry.display);
        }
    }

    let mut assignments = Vec::new();
    for display in displays {
        let mut stack: Vec<&CardStackEntry> = entries
            .iter()
            .filter(|entry| entry.display == display)
            .collect();
        stack.sort_by_key(|entry| std::cmp::Reverse(entry.id));
        for (slot, entry) in stack.iter().enumerate() {
            assignments.push((entry.id, slot));
        }
    }
    assignments
}

/// The cards that must leave so the newest one fits on its display. The oldest
/// unpinned card goes first; a card that is uploading is never dismissed, and
/// a pinned or uploading stack may overflow instead.
pub(super) fn cards_to_dismiss(
    entries: &[CardStackEntry],
    display: Option<CaptureDisplay>,
    capacity: usize,
) -> Vec<u64> {
    let mut stack: Vec<&CardStackEntry> = entries
        .iter()
        .filter(|entry| entry.display == display)
        .collect();
    stack.sort_by_key(|entry| entry.id);

    let mut dismissed = Vec::new();
    while stack.len() + 1 > capacity.max(1) {
        let leaving = stack
            .iter()
            .position(|entry| !entry.pinned && !entry.uploading)
            .or_else(|| stack.iter().position(|entry| !entry.uploading));
        let Some(index) = leaving else {
            break;
        };
        dismissed.push(stack.remove(index).id);
    }
    dismissed
}

/// One line a card writes on stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CardEvent {
    Used,
    Pinned(bool),
    Uploading(bool),
    Suspended,
    Shown,
    Closed,
    Room(usize),
    UploadNotice(UploadNotice),
}

pub(super) fn parse_card_event(line: &str) -> Option<CardEvent> {
    let line = line.trim_end_matches(['\n', '\r']);
    if line == crate::preview_launch::PREVIEW_USED_SIGNAL {
        return Some(CardEvent::Used);
    }
    if line == crate::preview_launch::PREVIEW_SUSPENDED_SIGNAL {
        return Some(CardEvent::Suspended);
    }
    if line == crate::preview_launch::PREVIEW_SHOWN_SIGNAL {
        return Some(CardEvent::Shown);
    }
    if line == crate::preview_launch::PREVIEW_CLOSED_SIGNAL {
        return Some(CardEvent::Closed);
    }
    if let Some(value) = line
        .strip_prefix(crate::preview_launch::PREVIEW_ROOM_SIGNAL)
        .and_then(|rest| rest.strip_prefix('\t'))
    {
        return value.trim().parse().ok().map(CardEvent::Room);
    }
    if let Some(value) = line
        .strip_prefix(crate::preview_launch::PREVIEW_PINNED_SIGNAL)
        .and_then(|rest| rest.strip_prefix('\t'))
    {
        return parse_card_flag(value).map(CardEvent::Pinned);
    }
    if let Some(value) = line
        .strip_prefix(crate::preview_launch::PREVIEW_UPLOADING_SIGNAL)
        .and_then(|rest| rest.strip_prefix('\t'))
    {
        return parse_card_flag(value).map(CardEvent::Uploading);
    }
    if let Some(value) = line
        .strip_prefix(crate::preview_launch::PREVIEW_UPLOAD_NOTICE_SIGNAL)
        .and_then(|rest| rest.strip_prefix('\t'))
    {
        return UploadNotice::parse(value).map(CardEvent::UploadNotice);
    }
    None
}

fn parse_card_flag(value: &str) -> Option<bool> {
    match value.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn write_card_stdin(stdin: &Arc<Mutex<ChildStdin>>, message: &str) {
    if let Ok(mut stdin) = stdin.lock() {
        let _ = writeln!(stdin, "{message}");
        let _ = stdin.flush();
    }
}

fn card_stack_entries(state: &DaemonState) -> Vec<CardStackEntry> {
    state
        .preview_cards
        .iter()
        .map(|card| {
            let (pinned, uploading) = card
                .status
                .lock()
                .map(|status| (status.pinned, status.uploading))
                .unwrap_or((false, false));
            CardStackEntry {
                id: card.id,
                display: card.display,
                pinned,
                uploading,
            }
        })
        .collect()
}

fn send_stack_slots(state: &mut DaemonState, display: Option<CaptureDisplay>) {
    let entries = card_stack_entries(state);
    for (id, slot) in stack_slot_assignments(&entries) {
        let Some(card) = state
            .preview_cards
            .iter()
            .find(|card| card.id == id && card.display == display)
        else {
            continue;
        };
        write_card_stdin(
            &card.stdin,
            &format!("{}\t{slot}", crate::preview_launch::PREVIEW_CARD_SLOT),
        );
    }
}

fn dismiss_card_locked(state: &mut DaemonState, id: u64) {
    let Some(index) = state.preview_cards.iter().position(|card| card.id == id) else {
        return;
    };
    let card = state.preview_cards.remove(index);
    write_card_stdin(&card.stdin, crate::preview_launch::PREVIEW_CARD_DISMISS);
    let mut child = card.child;
    // The card closes itself; reap it without holding up the caller.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

pub(super) struct AddedPreviewCard {
    pub stdin: Arc<Mutex<ChildStdin>>,
    shown: std::sync::mpsc::Receiver<()>,
}

/// Add a card to its display's stack: make room first, then renumber every
/// card there so the newest sits at slot 0.
pub(super) fn add_preview_card(
    state: &Arc<Mutex<DaemonState>>,
    mut child: Child,
    display: Option<CaptureDisplay>,
    used: Option<Arc<AtomicBool>>,
) -> Option<AddedPreviewCard> {
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let stdout = child.stdout.take();
    let stdin = Arc::new(Mutex::new(stdin));
    let status = Arc::new(Mutex::new(PreviewCardStatus {
        pinned: false,
        uploading: false,
        suspended_ack: false,
        shown: false,
    }));

    let capacity = display.filter(|display| display.height > 0).map(|display| {
        let scale = load_config().sanitized().quick_access_overlay_size;
        let slot_height = crate::capture::preview_card_slot_height(scale);
        (
            display,
            crate::capture::preview_cards_fitting(display.height, slot_height),
        )
    });

    let id = {
        let mut guard = state.lock().ok()?;
        guard.preview_card_sequence += 1;
        let id = guard.preview_card_sequence;

        if let Some((display, capacity)) = capacity {
            let entries = card_stack_entries(&guard);
            for card_id in cards_to_dismiss(&entries, Some(display), capacity) {
                dismiss_card_locked(&mut guard, card_id);
            }
        }

        guard.preview_cards.push(PreviewCard {
            id,
            child,
            stdin: stdin.clone(),
            display,
            status: status.clone(),
        });
        send_stack_slots(&mut guard, display);
        id
    };

    let (shown_tx, shown) = std::sync::mpsc::channel();
    if let Some(stdout) = stdout {
        watch_preview_card_events(id, stdout, used, status, state.clone(), shown_tx);
    }

    Some(AddedPreviewCard { stdin, shown })
}

pub(super) fn apply_screenshot_after_capture_actions(
    saved_path: std::path::PathBuf,
    state: Arc<Mutex<DaemonState>>,
    target_display: Option<CaptureDisplay>,
    unsaved_capture: bool,
) {
    let config = load_config().sanitized();
    // A capture the user never saved lives in app-owned storage, so it is
    // never renamed or indexed. Its path never changes, so it keeps the
    // one-shot flow at the end of this function.
    if !unsaved_capture {
        apply_saved_capture_after_capture_actions(saved_path, state, target_display, config);
        return;
    }

    state.lock().unwrap().last_capture_path = Some(saved_path.clone());

    let open_annotate = config.after_capture_open_annotate;
    let show_quick_access = config.after_capture_show_quick_access;

    // When auto-upload will put a share URL on the text clipboard, only copy the
    // image (not file:// URI). Otherwise the URI wins for a few seconds and
    // looks like "upload did nothing" when the user pastes.
    let defer_text_clipboard =
        crate::cloud::upload::should_defer_text_clipboard_to_share_url(&config);
    let configured_mode = crate::utils::clipboard::ScreenshotClipboardMode::from_config_value(
        &config.adv_clipboard_mode,
    );
    let mode = configured_mode.for_unsaved_capture();
    let unsaved_bitmap_only = mode == crate::utils::clipboard::ScreenshotClipboardMode::ImageOnly;
    let card_copy = crate::utils::clipboard::card_copy_kind(&config, true);

    // The card is spawned first: when it takes the copy over, its window holds
    // the focus a Wayland compositor needs before the clipboard selection is
    // accepted.
    let mut card_owns_copy = false;
    if show_quick_access {
        match crate::preview_launch::spawn_preview_subprocess_piped_on_display(
            &saved_path,
            target_display,
            card_copy,
        ) {
            Ok(child) => {
                let added = add_preview_card(&state, child, target_display, None);
                card_owns_copy = added.is_some() && card_copy.is_some();
            }
            Err(error) => {
                eprintln!(
                    "[daemon] Failed to spawn preview subprocess: {error}, falling back to in-app preview"
                );
                crate::preview_launch::show_preview_direct_on_display(
                    saved_path.clone(),
                    target_display,
                );
            }
        }
    }

    let clip_path = saved_path.clone();
    let clip_config = config.clone();
    if !card_owns_copy {
        std::thread::spawn(move || {
            if !clip_config.after_capture_copy_file_to_clipboard {
                return;
            }
            if defer_text_clipboard {
                if let Err(e) = crate::utils::clipboard::copy_image_to_clipboard(&clip_path) {
                    eprintln!("[daemon] Failed to copy screenshot image to clipboard: {e}");
                }
            } else if unsaved_bitmap_only {
                if let Err(e) = crate::utils::clipboard::copy_image_only_to_clipboard(&clip_path) {
                    eprintln!("[daemon] Failed to copy screenshot image to clipboard: {e}");
                }
            } else {
                copy_screenshot_to_clipboard(&clip_path, &clip_config);
            }
        });
    }

    // Upload when Cloud is configured and auto-upload is enabled (manual
    // Upload button on Quick Access still works for re-uploads).
    crate::cloud::upload::spawn_auto_upload_after_capture(saved_path.clone());

    if open_annotate {
        // Spawn editor as subprocess to avoid tokio runtime conflicts
        // The editor runs its own GTK main loop which doesn't work inside tokio
        spawn_editor_subprocess(saved_path);
    }
}

/// Run the after-capture actions for a normally saved capture. The Quick Access
/// card and the clipboard go out at once with the saved path, so a paste right
/// after the capture already works; naming then runs in the background, and
/// when it renames the file the card and a clipboard copy that still lists the
/// old file follow it. The auto-upload and the editor start with the final
/// path. Naming is still one pass: nothing renames the file afterwards.
fn apply_saved_capture_after_capture_actions(
    saved_path: std::path::PathBuf,
    state: Arc<Mutex<DaemonState>>,
    target_display: Option<CaptureDisplay>,
    config: crate::config::AppConfig,
) {
    state.lock().unwrap().last_capture_path = Some(saved_path.clone());

    // The card reports this when one of its actions ran before the final path
    // arrived: it keeps showing the saved path, so naming must keep that name.
    let keep_original_name = Arc::new(AtomicBool::new(false));
    let mut card_stdin = None;
    let mut first_frame = None;
    let card_copy = crate::utils::clipboard::card_copy_kind(&config, false);
    let mut card_owns_copy = false;

    if config.after_capture_show_quick_access {
        match crate::preview_launch::spawn_preview_subprocess_with_renames_on_display_and_copy(
            &saved_path,
            target_display,
            card_copy,
        ) {
            Ok(child) => {
                let added = add_preview_card(
                    &state,
                    child,
                    target_display,
                    Some(keep_original_name.clone()),
                );
                card_owns_copy = added.is_some() && card_copy.is_some();
                if let Some(card) = added {
                    card_stdin = Some(card.stdin);
                    first_frame = Some(card.shown);
                }
            }
            Err(error) => {
                // The in-process fallback builds every action on this path and
                // cannot follow a rename, so keep the name as it is.
                keep_original_name.store(true, Ordering::Relaxed);
                eprintln!(
                    "[daemon] Failed to spawn preview subprocess: {error}, falling back to in-app preview"
                );
                crate::preview_launch::show_preview_direct_on_display(
                    saved_path.clone(),
                    target_display,
                );
            }
        }
    }

    // Start loading the naming model while the text is read, so the AI name
    // does not wait for a cold start.
    if config.organizer_auto_name && crate::ai_names::ai_allowed(&config) {
        let tier = crate::ai_names::tier_from_setting(&config.organizer_ai_model);
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let _ = crate::ai_names::ensure_server(tier, deadline);
        });
    }

    std::thread::spawn(move || {
        // Copy before naming starts, on this thread, so the copy reads the file
        // under the name it was saved with. A card that owns the copy does it
        // itself once it has focus, and follows the rename on its own.
        let saved = saved_path.clone();
        if !card_owns_copy {
            copy_saved_capture_to_clipboard(&saved, &config);
        }

        // Before the first frame the card may not even have opened the
        // file yet. Never move it out from under a slow-starting card.
        if let Some(shown) = first_frame {
            match shown.recv_timeout(Duration::from_secs(2)) {
                Ok(()) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    keep_original_name.store(true, Ordering::Relaxed);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) if card_owns_copy => {
                    copy_saved_capture_to_clipboard(&saved, &config);
                }
                Err(_) => {}
            }
        }
        let gate = keep_original_name;
        let organized =
            crate::organizer_hook::organize_saved_capture_gated(saved_path, &config, &|| {
                !gate.load(Ordering::Relaxed)
            });
        let final_path = organized.path;

        if let Ok(mut guard) = state.lock() {
            guard.last_capture_path = Some(final_path.clone());
        }

        // Tell the card where the capture lives now. Naming is settled by this
        // point, so the card gets one path and nothing moves afterwards.
        if let Some(stdin) = card_stdin.as_ref() {
            write_card_stdin(stdin, &format!("path\t{}", final_path.display()));
        }

        // A copy that carries the file's path follows the rename, unless the
        // person has put something else on the clipboard since. The image
        // bytes of the other modes never change, so they stay as copied.
        if !card_owns_copy
            && final_path != saved
            && config.after_capture_copy_file_to_clipboard
            && crate::utils::clipboard::clipboard_lists_file(&saved)
        {
            copy_saved_capture_to_clipboard(&final_path, &config);
        }

        // These run against the settled path, so the card, the upload, and
        // the editor all agree on where the capture is.
        crate::cloud::upload::spawn_auto_upload_after_capture(final_path.clone());

        if config.after_capture_open_annotate {
            spawn_editor_subprocess(final_path.clone());
        }

        drop(card_stdin);
    });
}

/// Copy a saved capture the way the settings ask. When auto-upload will put a
/// share URL on the text clipboard, only the image goes on, so the URL is what
/// a later paste finds.
fn copy_saved_capture_to_clipboard(path: &std::path::Path, config: &crate::config::AppConfig) {
    if !config.after_capture_copy_file_to_clipboard {
        return;
    }
    if crate::cloud::upload::should_defer_text_clipboard_to_share_url(config) {
        if let Err(e) = crate::utils::clipboard::copy_image_to_clipboard(path) {
            eprintln!("[daemon] Failed to copy screenshot image to clipboard: {e}");
        }
    } else {
        copy_screenshot_to_clipboard(path, config);
    }
}

/// Read a card's stdout until it exits: the used line, its pin and upload
/// state, the suspend acknowledgement, a finished upload's result for the
/// daemon to post, and the exit that removes it from the stack.
fn watch_preview_card_events(
    card_id: u64,
    stdout: ChildStdout,
    used: Option<Arc<AtomicBool>>,
    status: Arc<Mutex<PreviewCardStatus>>,
    state: Arc<Mutex<DaemonState>>,
    shown: std::sync::mpsc::Sender<()>,
) {
    std::thread::spawn(move || {
        use std::io::BufRead;
        let mut removed_child = None;
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else {
                break;
            };
            match parse_card_event(&line) {
                Some(CardEvent::Used) => {
                    if let Some(used) = used.as_ref() {
                        used.store(true, Ordering::Relaxed);
                    }
                }
                Some(CardEvent::Pinned(pinned)) => {
                    if let Ok(mut status) = status.lock() {
                        status.pinned = pinned;
                    }
                }
                Some(CardEvent::Uploading(uploading)) => {
                    if let Ok(mut status) = status.lock() {
                        status.uploading = uploading;
                    }
                }
                Some(CardEvent::Suspended) => {
                    if let Ok(mut status) = status.lock() {
                        status.suspended_ack = true;
                    }
                }
                Some(CardEvent::Shown) => {
                    let _ = shown.send(());
                    if let Ok(mut status) = status.lock() {
                        status.shown = true;
                    }
                }
                Some(CardEvent::Closed) => {
                    if let Some(child) = remove_preview_card(&state, card_id) {
                        removed_child = Some(child);
                    }
                }
                Some(CardEvent::Room(capacity)) => make_room_for_card(&state, card_id, capacity),
                Some(CardEvent::UploadNotice(notice)) => {
                    post_upload_notice(&state, card_id, notice);
                }
                None => {}
            }
        }

        // stdout closing means the card is gone; the rest of its stack closes
        // up without it.
        if let Some(mut child) = removed_child.or_else(|| remove_preview_card(&state, card_id)) {
            let _ = child.wait();
        }
    });
}

/// Post a card's finished upload result from this long-lived process, then tell
/// the card whether the notification server accepted it.
///
/// The notification server drops a notification when its sender leaves the
/// bus, and the card exits after a successful upload, so the post happens
/// here. The D-Bus call blocks, and the card's reply needs the state lock, so
/// the card's stdin handle is cloned out and the lock released before either.
fn post_upload_notice(state: &Arc<Mutex<DaemonState>>, card_id: u64, notice: UploadNotice) {
    let UploadNotice { url, lines, copied } = notice;
    let heads_up = (!lines.is_empty()).then(|| crate::cloud::limit_prompt::UploadHeadsUp {
        lines,
        cards: Vec::new(),
    });
    let stdin = state.lock().ok().and_then(|guard| {
        guard
            .preview_cards
            .iter()
            .find(|card| card.id == card_id)
            .map(|card| card.stdin.clone())
    });
    let accepted = crate::cloud::copy_link_notice::notify_result(&url, heads_up.as_ref(), copied);
    if let Some(stdin) = stdin {
        write_card_stdin(
            &stdin,
            &format!(
                "{}\t{}",
                crate::preview_launch::PREVIEW_CARD_UPLOAD_NOTICE_RESULT,
                u8::from(accepted)
            ),
        );
    }
}

/// Take a card out of the stack and close the gap it leaves. Returns its
/// process so the caller can reap it once it exits.
fn remove_preview_card(state: &Arc<Mutex<DaemonState>>, card_id: u64) -> Option<Child> {
    let mut guard = state.lock().ok()?;
    let index = guard
        .preview_cards
        .iter()
        .position(|card| card.id == card_id)?;
    let card = guard.preview_cards.remove(index);
    send_stack_slots(&mut guard, card.display);
    Some(card.child)
}

/// The card measured how many cards fit on its display: dismiss the oldest
/// others there until it fits, the same way a new card makes room.
fn make_room_for_card(state: &Arc<Mutex<DaemonState>>, card_id: u64, capacity: usize) {
    let Ok(mut guard) = state.lock() else {
        return;
    };
    let Some(display) = guard
        .preview_cards
        .iter()
        .find(|card| card.id == card_id)
        .map(|card| card.display)
    else {
        return;
    };
    let others: Vec<CardStackEntry> = card_stack_entries(&guard)
        .into_iter()
        .filter(|entry| entry.id != card_id)
        .collect();
    let leaving = cards_to_dismiss(&others, display, capacity);
    if leaving.is_empty() {
        return;
    }
    for id in leaving {
        dismiss_card_locked(&mut guard, id);
    }
    send_stack_slots(&mut guard, display);
}

pub fn copy_screenshot_to_clipboard(path: &std::path::Path, config: &crate::config::AppConfig) {
    if !config.after_capture_copy_file_to_clipboard {
        return;
    }
    let mode = crate::utils::clipboard::ScreenshotClipboardMode::from_config_value(
        &config.adv_clipboard_mode,
    );
    if let Err(e) = crate::utils::clipboard::copy_screenshot_with_mode(path, mode) {
        eprintln!("[daemon] Failed to copy screenshot to clipboard: {e}");
    }
}

pub(super) fn save_and_open(
    capture: crate::backend::CaptureData,
    state: Arc<Mutex<DaemonState>>,
) -> bool {
    let config = load_config().sanitized();

    if !config.after_capture_save {
        let store = unsaved_capture_store(&state);
        match save_capture(
            &capture,
            &unsaved_capture_save_config(screenshot_save_config_from(&config), store.dir()),
        ) {
            Ok(path) => {
                eprintln!(
                    "[daemon] Save is disabled; keeping capture at {}",
                    path.display()
                );
                run_unsaved_capture_actions(path, state, None);
                true
            }
            Err(e) => {
                notify_screenshot_capture_failed("Unsaved", &e);
                false
            }
        }
    } else {
        match save_capture(&capture, &screenshot_save_config_from(&config)) {
            Ok(path) => {
                let path: std::path::PathBuf = path;
                eprintln!("[daemon] Saved: {}", path.display());
                crate::usage_telemetry::record_screenshot();
                apply_screenshot_after_capture_actions(path, state, None, false);
                true
            }
            Err(e) => {
                eprintln!("[daemon] Save error: {e}");
                false
            }
        }
    }
}

/// Save config for a capture that lands in app-owned storage because the user
/// turned auto-save off: always lossless PNG, never the export folder.
pub fn unsaved_capture_save_config(base: SaveConfig, dir: &std::path::Path) -> SaveConfig {
    base.with_format(ImageFormat::Png)
        .with_output_dir(dir)
        .with_prefix("unsaved")
}

fn unsaved_capture_store(state: &Arc<Mutex<DaemonState>>) -> UnsavedCaptureStore {
    let store = UnsavedCaptureStore::app_owned();
    store.clean_stale(last_capture_path(state).as_deref(), UNSAVED_CAPTURE_MAX_AGE);
    store
}

/// Telemetry and the normal after-capture actions for a capture that auto-save
/// did not write to the export folder, so Quick Access, annotate, the
/// clipboard, drag-and-drop and an auto-upload all work before the user
/// decides to save.
fn run_unsaved_capture_actions(
    path: std::path::PathBuf,
    state: Arc<Mutex<DaemonState>>,
    target_display: Option<CaptureDisplay>,
) {
    crate::usage_telemetry::record_screenshot();
    apply_screenshot_after_capture_actions(path, state, target_display, true);
}

pub(super) fn save_existing_png_and_open(path: std::path::PathBuf, state: Arc<Mutex<DaemonState>>) {
    save_existing_png_and_open_on_display(path, state, None);
}

fn save_existing_png_and_open_on_display(
    path: std::path::PathBuf,
    state: Arc<Mutex<DaemonState>>,
    target_display: Option<CaptureDisplay>,
) {
    let config = load_config().sanitized();
    if !config.after_capture_save {
        let store = unsaved_capture_store(&state);
        match store.keep(&path) {
            Ok(unsaved_path) => {
                eprintln!(
                    "[daemon] Save is disabled; keeping capture at {}",
                    unsaved_path.display()
                );
                run_unsaved_capture_actions(unsaved_path, state, target_display);
            }
            Err(err) => {
                eprintln!("[daemon] Could not store the unsaved capture: {err}");
                run_unsaved_capture_actions(path, state, target_display);
            }
        }
        return;
    }

    match save_existing_png(&path, &screenshot_save_config_from(&config)) {
        Ok(saved_path) => {
            eprintln!("[daemon] Saved: {}", saved_path.display());
            crate::usage_telemetry::record_screenshot();
            apply_screenshot_after_capture_actions(saved_path, state, target_display, false);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            eprintln!("[daemon] Save error: {e}");
        }
    }
}

pub(super) fn handle_import_web_scroll_capture(
    png_base64: String,
    page_url: String,
    page_title: String,
    state: Arc<Mutex<DaemonState>>,
) -> bool {
    use crate::backend::{CaptureData, PixelFormat};
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let decoded = match STANDARD.decode(png_base64.as_bytes()) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("[daemon] Web scroll import failed: invalid base64 payload: {e}");
            return false;
        }
    };

    let dyn_image = match image::load_from_memory(&decoded) {
        Ok(img) => img,
        Err(e) => {
            eprintln!("[daemon] Web scroll import failed: invalid image payload: {e}");
            return false;
        }
    };

    let rgba = dyn_image.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    let pixels = rgba.into_raw();

    if width == 0 || height == 0 {
        eprintln!("[daemon] Web scroll import failed: empty image");
        return false;
    }

    eprintln!(
        "[daemon] Importing web scroll capture ({}x{}, url={}, title={})",
        width, height, page_url, page_title
    );

    let capture = CaptureData::new(pixels, width, height, PixelFormat::RGBA32);
    save_and_open(capture, state)
}

pub(super) fn run_ocr_and_report(capture: crate::backend::CaptureData) {
    eprintln!("[daemon] OCR tool selected — extracting text from selected area...");

    let config = load_config().sanitized();
    let ocr_config = OcrConfig::default().with_language(&config.adv_ocr_language);

    match extract_text(&capture, &ocr_config) {
        Ok(result) => match &result.source {
            crate::ocr::ContentSource::QrCode => {
                eprintln!("[daemon] QR code decoded");
                crate::usage_telemetry::record_ocr();
                if result.copied_to_clipboard {
                    send_desktop_notification(
                        &crate::i18n::t("QR code decoded"),
                        &crate::i18n::t("URL copied to clipboard"),
                    );
                } else {
                    send_desktop_notification(
                        &crate::i18n::t("QR code decoded"),
                        &crate::i18n::t("Content extracted, but clipboard copy was unavailable"),
                    );
                }
            }
            crate::ocr::ContentSource::Ocr { confidence } => {
                eprintln!("[daemon] OCR successful (confidence: {}%)", confidence);
                crate::usage_telemetry::record_ocr();
                if result.copied_to_clipboard {
                    send_desktop_notification(
                        &crate::i18n::t("OCR complete"),
                        &crate::i18n::t("Text copied to clipboard"),
                    );
                } else {
                    send_desktop_notification(
                        &crate::i18n::t("OCR complete"),
                        &crate::i18n::t("Text extracted, but clipboard copy was unavailable"),
                    );
                }
            }
        },
        Err(err) => {
            eprintln!("[daemon] OCR failed: {err}");
            send_desktop_notification(&crate::i18n::t("OCR failed"), &err.to_string());
        }
    }
}

pub(super) fn last_capture_target(path: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    path.map(std::path::Path::to_path_buf)
}

pub(super) fn clipboard_missing_image_notification() -> (String, String) {
    (
        crate::i18n::t("Clipboard image unavailable"),
        crate::i18n::t("Clipboard does not contain an image to open"),
    )
}

pub(super) fn restore_recently_closed_target(
    path: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    last_capture_target(path)
}

pub(super) fn should_show_preview_after_toggle(
    preview_visible: bool,
    has_last_capture: bool,
) -> bool {
    !preview_visible && has_last_capture
}

/// Drop cards whose process ended and renumber the stacks they left.
pub(super) fn refresh_preview_cards(state: &mut DaemonState) -> bool {
    let mut removed = Vec::new();
    let mut index = 0;
    while index < state.preview_cards.len() {
        let exited = !matches!(state.preview_cards[index].child.try_wait(), Ok(None));
        if exited {
            removed.push(state.preview_cards.remove(index).display);
        } else {
            index += 1;
        }
    }
    for display in removed {
        send_stack_slots(state, display);
    }
    !state.preview_cards.is_empty()
}

pub(super) fn preview_visible(state: &Arc<Mutex<DaemonState>>) -> bool {
    state
        .lock()
        .map(|mut guard| refresh_preview_cards(&mut guard))
        .unwrap_or(false)
}

pub(super) fn last_capture_path(state: &Arc<Mutex<DaemonState>>) -> Option<std::path::PathBuf> {
    state
        .lock()
        .ok()
        .and_then(|guard| guard.last_capture_path.clone())
}

/// Close every live card, as the preview toggle does today.
pub(super) fn stop_preview_overlay(state: &Arc<Mutex<DaemonState>>) -> bool {
    let cards = match state.lock() {
        Ok(mut guard) => {
            refresh_preview_cards(&mut guard);
            std::mem::take(&mut guard.preview_cards)
        }
        Err(_) => return false,
    };

    let had_cards = !cards.is_empty();
    for mut card in cards {
        let _ = card.child.kill();
        let _ = card.child.wait();
    }
    had_cards
}

/// How long a returning stack waits for a card the capture just added to
/// present its first frame.
const CARD_FIRST_FRAME_WAIT: Duration = Duration::from_millis(1500);

/// The cards a returning stack has to wait for: the ones it did not suspend
/// that are still listed but have not shown a frame yet.
fn cards_awaiting_first_frame(suspended_ids: &[u64], listed: &[(u64, bool)]) -> Vec<u64> {
    listed
        .iter()
        .filter(|(id, shown)| !*shown && !suspended_ids.contains(id))
        .map(|(id, _)| *id)
        .collect()
}

/// Cards hide while a capture starts, then come back when the guard drops.
pub(super) struct SuspendPreviewCards {
    state: Arc<Mutex<DaemonState>>,
    suspended_ids: Vec<u64>,
}

impl Drop for SuspendPreviewCards {
    fn drop(&mut self) {
        // A capture can add a card while the others are away. That card shows
        // itself only once its process has drawn a frame, so resuming at once
        // would bring the older cards back long before it appears.
        let deadline = Instant::now() + CARD_FIRST_FRAME_WAIT;
        loop {
            let waiting = self
                .state
                .lock()
                .map(|guard| {
                    let listed: Vec<(u64, bool)> = guard
                        .preview_cards
                        .iter()
                        .map(|card| {
                            let shown = card
                                .status
                                .lock()
                                .map(|status| status.shown)
                                .unwrap_or(true);
                            (card.id, shown)
                        })
                        .collect();
                    cards_awaiting_first_frame(&self.suspended_ids, &listed)
                })
                .unwrap_or_default();
            if waiting.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let mut displays = Vec::new();
        for card in &guard.preview_cards {
            if !displays.contains(&card.display) {
                displays.push(card.display);
            }
        }
        // A suspended card follows its slot at once, so send the slots first:
        // every card then comes back already placed, in the same moment the
        // new card is visible.
        for display in displays {
            send_stack_slots(&mut guard, display);
        }
        for card in &guard.preview_cards {
            write_card_stdin(&card.stdin, crate::preview_launch::PREVIEW_CARD_RESUME);
        }
    }
}

/// Hide every card and wait for each to confirm it is out of the picture, up
/// to 400 ms in total. A card that exits counts as hidden.
pub(super) fn suspend_preview_cards(state: &Arc<Mutex<DaemonState>>) -> SuspendPreviewCards {
    let mut targets: Vec<(u64, Arc<Mutex<PreviewCardStatus>>)> = Vec::new();
    if let Ok(mut guard) = state.lock() {
        refresh_preview_cards(&mut guard);
        for card in &guard.preview_cards {
            if let Ok(mut status) = card.status.lock() {
                status.suspended_ack = false;
            }
            write_card_stdin(&card.stdin, crate::preview_launch::PREVIEW_CARD_SUSPEND);
            targets.push((card.id, card.status.clone()));
        }
    }

    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        let all_hidden = state
            .lock()
            .map(|guard| {
                targets.iter().all(|(id, status)| {
                    let listed = guard.preview_cards.iter().any(|card| card.id == *id);
                    !listed
                        || status
                            .lock()
                            .map(|status| status.suspended_ack)
                            .unwrap_or(false)
                })
            })
            .unwrap_or(true);
        if all_hidden {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let suspended_ids = targets.iter().map(|(id, _)| *id).collect();
    SuspendPreviewCards {
        state: state.clone(),
        suspended_ids,
    }
}

/// Ask for a destination for the last capture and write it there.
///
/// The chooser runs in its own GTK process so the daemon keeps its own context;
/// a second request while one is still open is ignored.
pub(super) fn handle_save_last_capture(state: Arc<Mutex<DaemonState>>) {
    let Some(path) = last_capture_path(&state) else {
        eprintln!("[daemon] No screenshot available to save.");
        notify_no_screenshot_to_save();
        return;
    };

    if !crate::capture::save_dialog::is_supported_screenshot(&path) || !path.exists() {
        eprintln!(
            "[daemon] Cannot save {}: not an available screenshot file",
            path.display()
        );
        notify_no_screenshot_to_save();
        return;
    }

    let mut guard = match state.lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };

    if let Some(child) = guard.save_capture_child.as_mut() {
        if child.try_wait().ok().flatten().is_none() {
            eprintln!("[daemon] A save dialog is already open.");
            return;
        }
        guard.save_capture_child = None;
    }

    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));
    match std::process::Command::new(&exe)
        .arg("save-capture-internal")
        .arg(&path)
        .spawn()
    {
        Ok(child) => guard.save_capture_child = Some(child),
        Err(error) => {
            guard.save_capture_child = None;
            eprintln!("[daemon] Failed to open the save dialog: {error}");
            send_desktop_notification(
                &crate::i18n::t("Screenshot not saved"),
                &crate::i18n::tfmt("Save failed: {message}", &[("message", &error.to_string())]),
            );
        }
    }
}

fn notify_no_screenshot_to_save() {
    send_desktop_notification(
        &crate::i18n::t("Screenshot not saved"),
        &crate::i18n::t("No screenshot is available to save"),
    );
}

pub(super) fn show_preview_for_path(
    path: std::path::PathBuf,
    state: &Arc<Mutex<DaemonState>>,
) -> bool {
    match crate::preview_launch::spawn_preview_subprocess_piped_on_display(&path, None, None) {
        Ok(child) => add_preview_card(state, child, None, None).is_some(),
        Err(error) => {
            eprintln!(
                "[daemon] Failed to spawn preview subprocess: {error}, falling back to in-app preview"
            );
            crate::preview_launch::show_preview_direct_on_display(path, None);
            false
        }
    }
}

pub(super) fn toggle_preview_overlay(state: &Arc<Mutex<DaemonState>>) -> bool {
    let visible = preview_visible(state);
    let target = last_capture_path(state);

    if !should_show_preview_after_toggle(visible, target.is_some()) {
        return stop_preview_overlay(state);
    }

    target
        .map(|path| show_preview_for_path(path, state))
        .unwrap_or(false)
}

pub(super) fn import_clipboard_image_to_temp_png() -> anyhow::Result<std::path::PathBuf> {
    let mut clipboard = arboard::Clipboard::new().context("Failed to access clipboard")?;
    let image = clipboard
        .get_image()
        .context("Clipboard does not contain an image")?;

    let width = u32::try_from(image.width).context("Clipboard image width out of range")?;
    let height = u32::try_from(image.height).context("Clipboard image height out of range")?;
    let bytes = image.bytes.into_owned();
    let rgba = image::RgbaImage::from_raw(width, height, bytes)
        .context("Clipboard image has invalid RGBA data")?;

    let path = std::env::temp_dir().join(format!(
        "apexshot_clipboard_{}.png",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    crate::utils::png_io::save_rgba_image(&path, &rgba)
        .with_context(|| format!("Failed to save clipboard image to {}", path.display()))?;
    Ok(path)
}

pub(super) fn send_desktop_notification(summary: &str, body: &str) {
    crate::utils::notify::desktop_notification(summary, body);
}

/// Surface a capture failure to the user. Failures are never silent.
/// Cancel / launch-blocked paths should not call this.
pub(super) fn notify_screenshot_capture_failed(context: &str, err: &impl std::fmt::Display) {
    let technical = err.to_string();
    eprintln!("[daemon] {context} capture failed: {technical}");
    let body = user_facing_capture_failure_message(&technical);
    send_desktop_notification(&crate::i18n::t("Screenshot failed"), &body);
}

pub(super) fn show_settings_subprocess() {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));

    if let Err(e) = std::process::Command::new(&exe).arg("settings").spawn() {
        eprintln!("[daemon] Failed to spawn settings window: {e}");
    }
}

/// Open the standalone update window in its own process. The daemon only
/// announces a release; the window resolves, downloads, and installs it.
/// Returns whether the process started, so the caller can fall back to a
/// notification when it did not.
pub(super) fn spawn_update_window_subprocess(force: bool) -> bool {
    let exe = crate::update_window::binary_path();
    let mut command = std::process::Command::new(exe);
    command.arg("update-window");
    if force {
        command.arg("--force");
    }
    match command.spawn() {
        Ok(mut child) => {
            // The daemon outlives the window; reap the child so it does not
            // leave a zombie behind when the window closes.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(error) => {
            eprintln!("[daemon] Failed to spawn update window: {error}");
            false
        }
    }
}

/// Open the release-highlights window in its own process. The daemon decides
/// once per version whether it is due; this only starts the window.
pub(super) fn spawn_whats_new_subprocess() -> bool {
    let exe = crate::update_window::binary_path();
    match std::process::Command::new(exe).arg("whats-new").spawn() {
        Ok(mut child) => {
            // The daemon outlives the window; reap the child so it does not
            // leave a zombie behind when the window closes.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(error) => {
            eprintln!("[daemon] Failed to spawn the What's new window: {error}");
            false
        }
    }
}

pub(super) fn spawn_history_subprocess() {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));

    if let Err(e) = std::process::Command::new(&exe).arg("history").spawn() {
        eprintln!("[daemon] Failed to spawn history window: {e}");
    }
}

/// Spawn the recording editor without an initial video.
pub(super) fn spawn_empty_video_editor_subprocess() {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));

    if let Err(e) = std::process::Command::new(&exe).arg("video-editor").spawn() {
        eprintln!("[daemon] Failed to spawn video editor: {e}");
    }
}

pub(super) fn spawn_empty_image_editor_subprocess() {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));

    if let Err(e) = std::process::Command::new(&exe).arg("image-editor").spawn() {
        eprintln!("[daemon] Failed to spawn image editor: {e}");
    }
}

/// Spawn `apexshot edit <path>` as a subprocess on desktops that need process
/// isolation. KDE Wayland opens the editor directly to avoid extra taskbar /
/// loading artifacts in Plasma.
pub fn spawn_editor_subprocess(path: std::path::PathBuf) {
    if crate::preview_launch::should_use_direct_editor_launch() {
        if let Err(e) = crate::capture::open_image_editor(path) {
            eprintln!("[daemon] Failed to open editor directly: {e}");
        }
        return;
    }

    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("apexshot"));

    if let Err(e) = std::process::Command::new(&exe)
        .arg("edit")
        .arg(&path)
        .spawn()
    {
        eprintln!("[daemon] Failed to spawn editor subprocess: {e}");
    }
}

/// Hand a file to the desktop's default application.
///
/// Shared with the History window so "open in default app" behaves identically
/// whether it comes from the tray or from a history card.
pub fn open_file(path: std::path::PathBuf) -> Result<(), String> {
    crate::utils::open::open_path(&path)
}

#[cfg(test)]
pub(super) fn screenshot_timer_delay_duration(seconds: u32) -> Option<std::time::Duration> {
    if seconds == 0 {
        None
    } else {
        Some(std::time::Duration::from_secs(seconds as u64))
    }
}

#[cfg(test)]
pub(super) fn screenshot_timer_supported(action: &str) -> bool {
    matches!(action, "screen" | "window")
}

pub(super) fn handle_capture_area(
    state: Arc<Mutex<DaemonState>>,
    session_guard: CaptureOverlayGuard<'static>,
) {
    let Some(_session_guard) = validate_capture_session_guard("area", session_guard) else {
        return;
    };
    // Cards step out of the way for the capture and return when it ends.
    let _cards = suspend_preview_cards(&state);
    handle_capture_area_with_active_session(state);
}

pub(super) fn handle_quick_capture(
    state: Arc<Mutex<DaemonState>>,
    session_guard: CaptureOverlayGuard<'static>,
) {
    let Some(_session_guard) = validate_capture_session_guard("quick-capture", session_guard)
    else {
        return;
    };
    let _cards = suspend_preview_cards(&state);
    let gtk_tx = state.lock().unwrap().gtk_tx.clone();
    let layer_shell_menu = gtk_tx.as_ref().and_then(|gtk_tx| {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        if gtk_tx
            .send(super::GtkWork::QuickCaptureLayerShellMenu { reply: reply_tx })
            .is_err()
        {
            return None;
        }
        Some(reply_rx.recv())
    });
    let result = match layer_shell_menu {
        Some(Ok(Ok(Some(result)))) => Ok(result),
        Some(Ok(Ok(None))) | None | Some(Err(_)) => {
            open_quick_capture_via_cpp().map_err(anyhow::Error::from)
        }
        Some(Ok(Err(error))) => Err(anyhow::Error::msg(error)),
    };
    handle_interactive_capture_result(result, state, gtk_tx, "Quick Capture");
}

pub(super) fn handle_capture_crosshair(
    state: Arc<Mutex<DaemonState>>,
    session_guard: CaptureOverlayGuard<'static>,
) {
    let Some(_session_guard) = validate_capture_session_guard("crosshair", session_guard) else {
        return;
    };
    // Cards step out of the way for the capture and return when it ends.
    let _cards = suspend_preview_cards(&state);
    handle_capture_crosshair_with_active_session(state);
}

fn handle_portal_only_still_capture(
    state: Arc<Mutex<DaemonState>>,
    interactive: bool,
    label: &str,
) {
    match capture_still_via_portal(interactive) {
        Ok(capture) => {
            let _ = save_and_open(capture, state);
        }
        Err(crate::overlay::SelectionError::Cancelled) => {
            eprintln!("[daemon] {label} capture cancelled.");
        }
        Err(err) if is_launch_blocked_error(&err) => {
            eprintln!("[daemon] {label} capture blocked: {err}");
        }
        Err(err) => {
            notify_screenshot_capture_failed(label, &err);
        }
    }
}

pub(super) fn handle_capture_area_with_active_session(state: Arc<Mutex<DaemonState>>) {
    if crate::capture_overlay::requires_portal_still_capture() {
        handle_portal_only_still_capture(state, true, "Area");
        return;
    }

    let gtk_tx = state.lock().unwrap().gtk_tx.clone();

    let cpp_area_init = if let Some(gtk_tx) = gtk_tx.clone() {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        match gtk_tx.send(super::GtkWork::CaptureAreaInit { reply: reply_tx }) {
            Ok(()) => match reply_rx.recv() {
                Ok(result) => result.map_err(anyhow::Error::msg),
                Err(err) => Err(anyhow::anyhow!(
                    "GTK main-thread area-init reply failed: {err}"
                )),
            },
            Err(err) => Err(anyhow::anyhow!(
                "GTK main-thread area-init dispatch failed: {err}"
            )),
        }
    } else {
        capture_area_file_via_cpp().map_err(anyhow::Error::from)
    };

    handle_interactive_capture_result(cpp_area_init, state, gtk_tx, "Area");
}

fn handle_interactive_capture_result(
    result: anyhow::Result<AreaCapturePathResult>,
    state: Arc<Mutex<DaemonState>>,
    gtk_tx: Option<std::sync::mpsc::Sender<GtkWork>>,
    label: &str,
) {
    match result {
        Ok(AreaCapturePathResult::Captured(path)) => {
            save_existing_png_and_open(path, state);
        }
        Ok(AreaCapturePathResult::CapturedOnDisplay(path, display)) => {
            save_existing_png_and_open_on_display(path, state, Some(display));
        }
        Ok(AreaCapturePathResult::ScrollCaptured(path)) => {
            save_existing_png_and_open(path, state);
        }
        Ok(AreaCapturePathResult::OcrRequested(capture)) => {
            run_ocr_and_report(capture);
        }
        Ok(AreaCapturePathResult::Cancelled) => {
            eprintln!("[daemon] {label} cancelled.");
        }
        Ok(AreaCapturePathResult::RecordingConfigUpdated) => {
            eprintln!("[daemon] Recording overlay state updated.");
        }
        Ok(AreaCapturePathResult::RecordingRequested(request)) => {
            if let Err(err) = run_overlay_recording_request_with_gtk(request, gtk_tx.clone()) {
                if err
                    .downcast_ref::<crate::recording::RecordError>()
                    .is_some_and(|e| matches!(e, crate::recording::RecordError::Cancelled))
                {
                    eprintln!("[daemon] Recording cancelled by user.");
                    return;
                }
                eprintln!("[daemon] Recording failed: {err}");
                // A missing shell extension has its own, more helpful message,
                // and the controls outcome handler leaves that case to this one.
                if err
                    .to_string()
                    .contains("GNOME Shell extension is not installed")
                {
                    send_desktop_notification(
                        &crate::i18n::t("Recording failed"),
                        &crate::i18n::t(
                            "GNOME Shell extension is not installed. Please install the ApexShot GNOME extension first.",
                        ),
                    );
                    return;
                }
                // The controls outcome handler already showed the single
                // failure notification; only log it here.
                if err
                    .downcast_ref::<crate::recording::RecordingFailureNotified>()
                    .is_some()
                {
                    return;
                }
                send_desktop_notification(&crate::i18n::t("Recording failed"), &err.to_string());
            }
        }
        Err(err) => {
            if err
                .downcast_ref::<crate::overlay::SelectionError>()
                .is_some_and(is_launch_blocked_error)
            {
                eprintln!("[daemon] {label} blocked: {err}");
                return;
            }
            notify_screenshot_capture_failed(label, &err);
        }
    }
}

pub(super) fn handle_capture_crosshair_with_active_session(state: Arc<Mutex<DaemonState>>) {
    if crate::capture_overlay::requires_portal_still_capture() {
        handle_portal_only_still_capture(state, true, "Crosshair");
        return;
    }

    let gtk_tx = state.lock().unwrap().gtk_tx.clone();

    let crosshair = if let Some(gtk_tx) = gtk_tx {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        match gtk_tx.send(super::GtkWork::CaptureCrosshair { reply: reply_tx }) {
            Ok(()) => match reply_rx.recv() {
                Ok(result) => result.map_err(|err| match err.as_str() {
                    "cancelled" => crate::overlay::SelectionError::Cancelled,
                    other => crate::overlay::SelectionError::InitError(other.to_string()),
                }),
                Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                    "GTK main-thread crosshair reply failed: {err}"
                ))),
            },
            Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                "GTK main-thread crosshair dispatch failed: {err}"
            ))),
        }
    } else {
        capture_crosshair_file_via_cpp()
    };

    match crosshair {
        Ok(path) => {
            save_existing_png_and_open(path, state);
        }
        Err(err) if is_launch_blocked_error(&err) => {
            eprintln!("[daemon] Crosshair capture blocked: {err}");
        }
        Err(crate::overlay::SelectionError::Cancelled) => {
            eprintln!("[daemon] Crosshair capture cancelled.");
        }
        Err(err) => {
            notify_screenshot_capture_failed("Crosshair", &err);
        }
    }
}

pub(super) fn handle_capture_previous_area(
    state: Arc<Mutex<DaemonState>>,
    session_guard: CaptureOverlayGuard<'static>,
) {
    let Some(_session_guard) = validate_capture_session_guard("previous-area", session_guard)
    else {
        return;
    };
    // Cards step out of the way for the capture and return when it ends.
    let _cards = suspend_preview_cards(&state);

    let gtk_tx = state.lock().unwrap().gtk_tx.clone();
    let previous = if let Some(gtk_tx) = gtk_tx {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        match gtk_tx.send(super::GtkWork::CapturePreviousArea { reply: reply_tx }) {
            Ok(()) => match reply_rx.recv() {
                Ok(result) => result.map_err(|err| match err.as_str() {
                    "cancelled" => crate::overlay::SelectionError::Cancelled,
                    other => crate::overlay::SelectionError::InitError(other.to_string()),
                }),
                Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                    "GTK main-thread previous-area reply failed: {err}"
                ))),
            },
            Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                "GTK main-thread previous-area dispatch failed: {err}"
            ))),
        }
    } else {
        crate::capture_overlay::capture_previous_area_file_via_cpp()
    };

    match previous {
        Ok(Some(path)) => save_existing_png_and_open(path, state),
        Ok(None) => {
            eprintln!("[daemon] No previous capture area is available.");
            send_desktop_notification(
                &crate::i18n::t("Screenshot failed"),
                &crate::i18n::t("No previous capture area is available."),
            );
        }
        Err(err) if is_launch_blocked_error(&err) => {
            eprintln!("[daemon] Previous-area capture blocked: {err}");
        }
        Err(crate::overlay::SelectionError::Cancelled) => {
            eprintln!("[daemon] Previous-area capture cancelled.");
        }
        Err(err) => {
            notify_screenshot_capture_failed("Previous area", &err);
        }
    }
}

pub(super) fn handle_capture_screen(
    state: Arc<Mutex<DaemonState>>,
    session_guard: CaptureOverlayGuard<'static>,
) {
    let Some(_session_guard) = validate_capture_session_guard("screen", session_guard) else {
        return;
    };
    // Cards step out of the way for the capture and return when it ends.
    let _cards = suspend_preview_cards(&state);
    handle_capture_screen_with_active_session(state);
}

pub(super) fn handle_capture_screen_with_active_session(state: Arc<Mutex<DaemonState>>) {
    if crate::capture_overlay::requires_portal_still_capture() {
        handle_portal_only_still_capture(state, false, "Fullscreen");
        return;
    }

    let gtk_tx = state.lock().unwrap().gtk_tx.clone();

    let screen = if let Some(gtk_tx) = gtk_tx {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(0);
        match gtk_tx.send(super::GtkWork::CaptureScreen { reply: reply_tx }) {
            Ok(()) => match reply_rx.recv() {
                Ok(result) => result.map_err(|err| match err.as_str() {
                    "cancelled" => crate::overlay::SelectionError::Cancelled,
                    other => crate::overlay::SelectionError::InitError(other.to_string()),
                }),
                Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                    "GTK main-thread screen reply failed: {err}"
                ))),
            },
            Err(err) => Err(crate::overlay::SelectionError::InitError(format!(
                "GTK main-thread screen dispatch failed: {err}"
            ))),
        }
    } else {
        capture_screen_file_via_cpp()
    };

    match screen {
        Ok(path) => {
            save_existing_png_and_open(path, state);
        }
        Err(err) if is_launch_blocked_error(&err) => {
            eprintln!("[daemon] Fullscreen capture blocked: {err}");
        }
        Err(crate::overlay::SelectionError::Cancelled) => {
            eprintln!("[daemon] Fullscreen capture cancelled.");
        }
        Err(err) => {
            notify_screenshot_capture_failed("Fullscreen", &err);
        }
    }
}

pub(super) fn handle_capture_window(_state: Arc<Mutex<DaemonState>>) {
    // Keep legacy direct window actions from silently turning into area capture.
    // Quick Capture > Shot > Window remains available through the GUI.
    eprintln!(
        "[daemon] Legacy direct window capture is disabled. Use Quick Capture > Shot > Window."
    );
}

pub(super) fn acquire_capture_session_guard() -> Option<CaptureOverlayGuard<'static>> {
    reserve_capture_session().ok()
}

fn validate_capture_session_guard(
    context: &str,
    guard: CaptureOverlayGuard<'static>,
) -> Option<CaptureOverlayGuard<'static>> {
    match validate_capture_session(guard) {
        Ok(guard) => Some(guard),
        Err(reason) => {
            eprintln!(
                "[daemon] Refusing {context} request after capture validation failed: {reason:?}."
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY_A: CaptureDisplay = CaptureDisplay {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    const DISPLAY_B: CaptureDisplay = CaptureDisplay {
        x: 1920,
        y: 0,
        width: 2560,
        height: 1440,
    };

    fn entry(
        id: u64,
        display: Option<CaptureDisplay>,
        pinned: bool,
        uploading: bool,
    ) -> CardStackEntry {
        CardStackEntry {
            id,
            display,
            pinned,
            uploading,
        }
    }

    #[test]
    fn card_event_reads_every_line_a_card_writes() {
        assert_eq!(
            parse_card_event("apexshot-preview:used\n"),
            Some(CardEvent::Used)
        );
        assert_eq!(
            parse_card_event("apexshot-preview:pinned\t1\n"),
            Some(CardEvent::Pinned(true))
        );
        assert_eq!(
            parse_card_event("apexshot-preview:pinned\t0\r\n"),
            Some(CardEvent::Pinned(false))
        );
        assert_eq!(
            parse_card_event("apexshot-preview:uploading\t1"),
            Some(CardEvent::Uploading(true))
        );
        assert_eq!(
            parse_card_event("apexshot-preview:uploading\t0"),
            Some(CardEvent::Uploading(false))
        );
        assert_eq!(
            parse_card_event("apexshot-preview:suspended\n"),
            Some(CardEvent::Suspended)
        );
        assert_eq!(
            parse_card_event("apexshot-preview:shown\n"),
            Some(CardEvent::Shown)
        );
    }

    #[test]
    fn card_event_reads_an_upload_notice_and_rejects_bad_json() {
        let payload = r#"{"url":"https://cloud.example/s/abc","lines":["9 of 10 free uploads\nused this month."],"copied":true}"#;
        let line = format!(
            "{}\t{}",
            crate::preview_launch::PREVIEW_UPLOAD_NOTICE_SIGNAL,
            payload
        );
        assert_eq!(
            parse_card_event(&line),
            Some(CardEvent::UploadNotice(UploadNotice {
                url: "https://cloud.example/s/abc".to_string(),
                lines: vec!["9 of 10 free uploads\nused this month.".to_string()],
                copied: true,
            }))
        );
        let broken = format!(
            "{}\t{{\"url\":}}",
            crate::preview_launch::PREVIEW_UPLOAD_NOTICE_SIGNAL
        );
        assert_eq!(parse_card_event(&broken), None);
        let bare = crate::preview_launch::PREVIEW_UPLOAD_NOTICE_SIGNAL;
        assert_eq!(parse_card_event(bare), None);
    }

    #[test]
    fn cards_awaiting_first_frame_waits_only_for_cards_the_capture_added() {
        assert_eq!(
            cards_awaiting_first_frame(&[1, 2], &[(1, true), (2, true)]),
            Vec::<u64>::new(),
            "a stack with no new card resumes at once"
        );
        assert_eq!(
            cards_awaiting_first_frame(&[1, 2], &[(1, true), (2, true), (3, false)]),
            vec![3],
            "the card the capture added holds the stack until it shows"
        );
        assert_eq!(
            cards_awaiting_first_frame(&[1, 2], &[(1, true), (2, true), (3, true)]),
            Vec::<u64>::new(),
            "a new card that already showed does not delay the stack"
        );
        assert_eq!(
            cards_awaiting_first_frame(&[1, 2], &[(1, true)]),
            Vec::<u64>::new(),
            "a card that left the stack does not hold it back"
        );
        assert_eq!(
            cards_awaiting_first_frame(&[1, 2], &[(1, true), (2, false)]),
            Vec::<u64>::new(),
            "a card the capture suspended never holds its own stack back"
        );
    }

    #[test]
    fn card_event_ignores_garbage() {
        assert_eq!(parse_card_event(""), None);
        assert_eq!(parse_card_event("apexshot-preview:pinned"), None);
        assert_eq!(parse_card_event("apexshot-preview:pinned\t2"), None);
        assert_eq!(parse_card_event("apexshot-preview:pinned\ttrue"), None);
        assert_eq!(parse_card_event("apexshot-preview:uploading\t"), None);
        assert_eq!(parse_card_event("suspend"), None);
        assert_eq!(parse_card_event("apexshot-preview:done"), None);
        assert_eq!(
            parse_card_event("apexshot-preview:closed\n"),
            Some(CardEvent::Closed)
        );
        assert_eq!(
            parse_card_event("apexshot-preview:room\t4"),
            Some(CardEvent::Room(4))
        );
        assert_eq!(parse_card_event("apexshot-preview:room\tmany"), None);
        assert_eq!(parse_card_event("apexshot-preview:room"), None);
    }

    #[test]
    fn stack_slots_put_the_newest_card_at_the_bottom() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, false),
            entry(2, Some(DISPLAY_A), false, false),
            entry(3, Some(DISPLAY_A), false, false),
        ];

        let assignments = stack_slot_assignments(&entries);

        assert_eq!(assignments, vec![(3, 0), (2, 1), (1, 2)]);
    }

    #[test]
    fn stack_slots_keep_displays_apart() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, false),
            entry(2, Some(DISPLAY_B), false, false),
            entry(3, Some(DISPLAY_A), false, false),
            entry(4, None, false, false),
            entry(5, None, false, false),
        ];

        let mut assignments = stack_slot_assignments(&entries);
        assignments.sort_unstable();

        assert_eq!(assignments, vec![(1, 1), (2, 0), (3, 0), (4, 1), (5, 0)]);
    }

    #[test]
    fn room_dismisses_the_oldest_unpinned_card_first() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, false),
            entry(2, Some(DISPLAY_A), false, false),
            entry(3, Some(DISPLAY_A), false, false),
        ];

        // Two slots, so the two oldest cards leave to seat the newest.
        assert_eq!(cards_to_dismiss(&entries, Some(DISPLAY_A), 2), vec![1, 2]);
    }

    #[test]
    fn room_pins_only_hold_while_an_unpinned_card_can_leave() {
        let entries = [
            entry(1, Some(DISPLAY_A), true, false),
            entry(2, Some(DISPLAY_A), false, false),
            entry(3, Some(DISPLAY_A), true, false),
        ];

        // The unpinned card goes first, then the fallback takes the oldest.
        assert_eq!(cards_to_dismiss(&entries, Some(DISPLAY_A), 2), vec![2, 1]);
    }

    #[test]
    fn room_never_dismisses_an_uploading_card() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, true),
            entry(2, Some(DISPLAY_A), true, true),
        ];

        assert!(cards_to_dismiss(&entries, Some(DISPLAY_A), 1).is_empty());
    }

    #[test]
    fn room_leaves_an_uploading_card_and_dismisses_the_rest() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, true),
            entry(2, Some(DISPLAY_A), true, false),
        ];

        assert_eq!(cards_to_dismiss(&entries, Some(DISPLAY_A), 1), vec![2]);
    }

    #[test]
    fn room_only_touches_the_incoming_cards_display() {
        let entries = [
            entry(1, Some(DISPLAY_A), false, false),
            entry(2, Some(DISPLAY_B), false, false),
        ];

        assert!(cards_to_dismiss(&entries, Some(DISPLAY_A), 2).is_empty());
        assert_eq!(cards_to_dismiss(&entries, Some(DISPLAY_A), 1), vec![1]);
    }
}
