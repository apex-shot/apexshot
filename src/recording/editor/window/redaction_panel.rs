use super::tool_sidebar::{FillSlider, PausePlayback, ToolSidebar, TOOL_SIDEBAR_WIDTH};
use crate::i18n::t;
use crate::recording::editor::model::{EditorTool, VideoEditState};
use crate::recording::editor::redaction::{
    remaining_scan_targets, scan_redactions, RedactionGroup, RedactionKind, RedactionKindFilter,
    RedactionNotice, RedactionStyle, ScanEnd, ScanFrame, ScanHit, ScanTargets,
    SCAN_DONE_FADE_SECONDS, SCAN_DONE_HOLD_SECONDS,
};
use gtk4::{
    glib, prelude::*, Align, Box as GtkBox, Button, Label, MediaStream, Orientation, PolicyType,
    ScrolledWindow, ToggleButton,
};
use std::cell::{Cell, RefCell};
#[cfg(test)]
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

struct PanelSnapshot {
    has_video: bool,
    scanning: bool,
    /// Detectors the running scan was asked for, which the busy card follows.
    scan_requested: Option<ScanTargets>,
    /// Detectors whose scan has finished in this session.
    scanned: ScanTargets,
    drawing: bool,
    can_undo: bool,
    notice: Option<RedactionNotice>,
    mask_filter: RedactionKindFilter,
    /// Masks of each kind in the project: face, text, drawn.
    kind_counts: [usize; 3],
    has_masks: bool,
    range: Option<RangeSnapshot>,
}

struct RangeSnapshot {
    start: f64,
    end: f64,
    playhead: f64,
    frame_rate: f64,
    duration: f64,
}

pub(super) fn build_redaction_panel(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
) -> ToolSidebar {
    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.set_hexpand(true);

    let review = GtkBox::new(Orientation::Vertical, 8);
    let mode_cards = super::redaction_modes::build_mode_cards({
        let state = state.clone();
        let on_change = on_change.clone();
        let pause_playback = pause_playback.clone();
        Rc::new(move |mode| {
            use super::redaction_modes::RedactionMode;
            let targets = match mode {
                RedactionMode::Everything => ScanTargets {
                    faces: true,
                    text: true,
                },
                RedactionMode::Faces => ScanTargets {
                    faces: true,
                    text: false,
                },
                RedactionMode::PrivateText => ScanTargets {
                    faces: false,
                    text: true,
                },
                RedactionMode::Draw => {
                    pause_playback();
                    {
                        let mut guard = state.lock().unwrap();
                        if redaction_scanning(&guard) || !guard.has_source_video() {
                            return;
                        }
                        guard.selected_tool = EditorTool::Redact;
                        guard.redact.drawing = !guard.redact.drawing;
                        guard.set_add_zoom_tool(false);
                    }
                    on_change();
                    return;
                }
            };
            request_redaction_scan(
                state.clone(),
                on_change.clone(),
                pause_playback.clone(),
                targets,
            );
        })
    });
    body.append(&mode_cards.widget);
    let style_controls = build_redaction_style_controls(state.clone(), on_change.clone());

    let notice_row = GtkBox::new(Orientation::Horizontal, 8);
    notice_row.set_hexpand(true);
    let notice = Label::new(None);
    notice.add_css_class("recording-editor-zoom-hint");
    notice.set_wrap(true);
    notice.set_wrap_mode(gtk4::pango::WrapMode::Word);
    notice.set_xalign(0.0);
    notice.set_max_width_chars(34);
    notice.set_hexpand(true);
    notice.set_visible(false);
    // A finished scan can be run again on demand; the button sits beside the
    // notice so a repeat scan costs one click without widening the panel.
    let scan_again = Button::with_label(&t("Scan again"));
    scan_again.add_css_class("recording-editor-zoom-reset");
    scan_again.set_valign(Align::Center);
    scan_again.set_visible(false);
    scan_again.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        let pause_playback = pause_playback.clone();
        move |_| {
            let targets = {
                let guard = state.lock().unwrap();
                if !guard.has_source_video() || redaction_scanning(&guard) {
                    return;
                }
                guard.redact.scanned
            };
            start_redaction_scan(
                state.clone(),
                on_change.clone(),
                pause_playback.clone(),
                targets,
                targets,
            );
        }
    });
    notice_row.append(&notice);
    notice_row.append(&scan_again);
    review.append(&notice_row);

    let undo = caption_button(&t("Undo mask change"));
    undo.add_css_class("recording-editor-zoom-reset");
    undo.set_halign(Align::Start);
    review.append(&undo);

    // The filter applies to findings in Layers while the Redact tool is active.
    let kind_filter = GtkBox::new(Orientation::Horizontal, 0);
    kind_filter.add_css_class("recording-editor-zoom-mode");
    kind_filter.add_css_class("recording-editor-redact-style-mode");
    kind_filter.set_homogeneous(true);
    kind_filter.set_visible(false);
    let all_filter = style_toggle(&t("All"));
    let face_filter = style_toggle(&t("Faces"));
    let text_filter = style_toggle(&t("Text"));
    let drawn_filter = style_toggle(&t("Drawn"));
    face_filter.set_group(Some(&all_filter));
    text_filter.set_group(Some(&all_filter));
    drawn_filter.set_group(Some(&all_filter));
    all_filter.set_active(true);
    kind_filter.append(&all_filter);
    kind_filter.append(&face_filter);
    kind_filter.append(&text_filter);
    kind_filter.append(&drawn_filter);
    review.append(&kind_filter);
    for (button, filter) in [
        (all_filter.clone(), RedactionKindFilter::All),
        (face_filter.clone(), RedactionKindFilter::Face),
        (text_filter.clone(), RedactionKindFilter::Text),
        (drawn_filter.clone(), RedactionKindFilter::Manual),
    ] {
        button.connect_clicked({
            let state = state.clone();
            let on_change = on_change.clone();
            move |_| {
                let mut guard = state.lock().unwrap();
                guard.redact.mask_filter = filter;
                if let Some(index) = guard.redact.selected {
                    if guard
                        .redactions
                        .get(index)
                        .is_some_and(|mask| !filter.includes(mask.kind))
                    {
                        guard.redact.selected = None;
                    }
                }
                drop(guard);
                on_change();
            }
        });
    }

    let range_row = GtkBox::new(Orientation::Horizontal, 8);
    range_row.set_hexpand(true);
    range_row.set_homogeneous(true);
    let start_at_text = t("Start at playhead");
    let end_at_text = t("End at playhead");
    let start_at = caption_button(&start_at_text);
    start_at.add_css_class("recording-editor-zoom-mode-btn");
    let end_at = caption_button(&end_at_text);
    end_at.add_css_class("recording-editor-zoom-mode-btn");
    range_row.append(&start_at);
    range_row.append(&end_at);
    range_row.set_visible(false);
    review.append(&range_row);

    body.append(&review);
    body.append(&style_controls.widget);
    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-zoom-scroll");
    // External, not Never: Never passes the content's natural width up, so the
    // sidebar grew whenever a wider row appeared. The content fills the
    // sidebar instead; a test keeps its minimum width inside it.
    scroll.set_policy(PolicyType::External, PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&body));
    panel.append(&scroll);

    let refreshing = Rc::new(Cell::new(false));

    undo.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| {
            {
                let mut guard = state.lock().unwrap();
                if !redaction_scanning(&guard) {
                    guard.undo_redaction_edit();
                }
            }
            on_change();
        }
    });

    start_at.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| adjust_manual_boundary(state.clone(), true, on_change.clone())
    });
    end_at.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| adjust_manual_boundary(state.clone(), false, on_change.clone())
    });

    let refresh = {
        let state = state.clone();
        let kind_filter = kind_filter.clone();
        let all_filter = all_filter.clone();
        let face_filter = face_filter.clone();
        let text_filter = text_filter.clone();
        let drawn_filter = drawn_filter.clone();
        let set_mode_active = mode_cards.set_active.clone();
        let set_mode_busy = mode_cards.set_busy.clone();
        let set_modes_sensitive = mode_cards.set_sensitive.clone();
        let style_refresh = style_controls.refresh.clone();
        let notice = notice.clone();
        let undo = undo.clone();
        let range_row = range_row.clone();
        let start_at = start_at.clone();
        let end_at = end_at.clone();
        let start_at_text = start_at_text.clone();
        let end_at_text = end_at_text.clone();
        let refreshing = refreshing.clone();
        Rc::new(move || {
            if refreshing.replace(true) {
                return;
            }
            let snapshot = panel_snapshot(&state);
            review.set_visible(
                !snapshot.scanning
                    && (snapshot.has_masks
                        || snapshot.drawing
                        || snapshot.can_undo
                        || matches!(
                            &snapshot.notice,
                            Some(
                                RedactionNotice::Failed(_)
                                    | RedactionNotice::Cancelled
                                    | RedactionNotice::ReadyWithWarning(_)
                            )
                        )),
            );
            {
                use super::redaction_modes::RedactionMode;
                let busy =
                    snapshot
                        .scan_requested
                        .map(|targets| match (targets.faces, targets.text) {
                            (true, true) => RedactionMode::Everything,
                            (true, false) => RedactionMode::Faces,
                            _ => RedactionMode::PrivateText,
                        });
                set_mode_busy(busy);
                set_mode_active(if snapshot.drawing {
                    Some(RedactionMode::Draw)
                } else {
                    busy.or(match snapshot.mask_filter {
                        RedactionKindFilter::Face if snapshot.scanned.faces => {
                            Some(RedactionMode::Faces)
                        }
                        RedactionKindFilter::Text if snapshot.scanned.text => {
                            Some(RedactionMode::PrivateText)
                        }
                        RedactionKindFilter::All
                            if snapshot.scanned.faces && snapshot.scanned.text =>
                        {
                            Some(RedactionMode::Everything)
                        }
                        _ => None,
                    })
                });
                set_modes_sensitive(snapshot.has_video && !snapshot.scanning);
            }
            style_refresh();
            undo.set_visible(snapshot.can_undo);
            undo.set_sensitive(!snapshot.scanning);
            // Kind filter: show only the segments whose kind has masks, and
            // put counts in the labels when the row has room for them.
            kind_filter.set_visible(snapshot.has_masks);
            let counts = snapshot.kind_counts;
            face_filter.set_visible(counts[0] > 0);
            text_filter.set_visible(counts[1] > 0);
            drawn_filter.set_visible(counts[2] > 0);
            let all_label = t("All");
            let face_label = t("Faces");
            let text_label = t("Text");
            let drawn_label = t("Drawn");
            let counted = kind_filter_counts_fit(
                &kind_filter,
                &[
                    (all_label.as_str(), 0, false),
                    (face_label.as_str(), counts[0], true),
                    (text_label.as_str(), counts[1], true),
                    (drawn_label.as_str(), counts[2], true),
                ],
            );
            set_kind_filter_label(&all_filter, &all_label, 0, false);
            set_kind_filter_label(&face_filter, &face_label, counts[0], counted);
            set_kind_filter_label(&text_filter, &text_label, counts[1], counted);
            set_kind_filter_label(&drawn_filter, &drawn_label, counts[2], counted);
            let active = snapshot.mask_filter;
            for (button, filter) in [
                (&all_filter, RedactionKindFilter::All),
                (&face_filter, RedactionKindFilter::Face),
                (&text_filter, RedactionKindFilter::Text),
                (&drawn_filter, RedactionKindFilter::Manual),
            ] {
                if button.is_active() != (filter == active) {
                    button.set_active(filter == active);
                }
            }

            if let Some(range) = &snapshot.range {
                range_row.set_visible(true);
                // Two full captions share the row only while they fit. Their
                // labels ellipsize, so the minimum width is safe either way;
                // this keeps the English wording readable rather than clipped
                // when a longer translation forces them to stack.
                // The row is homogeneous, so the wider caption sizes both.
                let widest = pango_text_width(&range_row, &start_at_text)
                    .max(pango_text_width(&range_row, &end_at_text))
                    + MODE_BUTTON_PADDING;
                let needed = 2.0 * widest + f64::from(range_row.spacing());
                let wanted = if needed <= content_width(&kind_filter) {
                    Orientation::Horizontal
                } else {
                    Orientation::Vertical
                };
                if range_row.orientation() != wanted {
                    range_row.set_orientation(wanted);
                }
                let start_valid = manual_interval_valid(
                    range.playhead,
                    range.end,
                    range.frame_rate,
                    range.duration,
                );
                let end_valid = manual_interval_valid(
                    range.start,
                    range.playhead,
                    range.frame_rate,
                    range.duration,
                );
                start_at.set_sensitive(!snapshot.scanning && start_valid);
                end_at.set_sensitive(!snapshot.scanning && end_valid);
            } else {
                range_row.set_visible(false);
            }

            let mut notice_text = None::<(String, Option<String>)>;
            if snapshot.drawing {
                notice_text = Some((
                    t("Drag over the area you want to cover. Esc cancels."),
                    None,
                ));
            } else if let Some(scan_notice) = &snapshot.notice {
                notice_text = Some(match scan_notice {
                    RedactionNotice::Cancelled => (t("Scan cancelled."), None),
                    RedactionNotice::Empty | RedactionNotice::Ready => (String::new(), None),
                    RedactionNotice::ReadyWithWarning(warning) => (
                        format!(
                            "{} {}",
                            t("Review the detected masks before exporting."),
                            t("The private text scan failed, so only faces were masked.")
                        ),
                        Some(warning.clone()),
                    ),
                    RedactionNotice::Failed(error) => {
                        (t("Scan failed. Try again."), Some(error.clone()))
                    }
                });
            }
            if let Some((text, detail)) = notice_text.filter(|(text, _)| !text.is_empty()) {
                notice.set_text(&text);
                notice.set_tooltip_text(detail.as_deref());
                notice.set_visible(true);
            } else {
                notice.set_visible(false);
                notice.set_tooltip_text(None);
            }
            scan_again.set_visible(
                !snapshot.scanning
                    && !snapshot.drawing
                    && snapshot.has_video
                    && snapshot.has_masks
                    && (snapshot.scanned.faces || snapshot.scanned.text),
            );
            refreshing.set(false);
        }) as Rc<dyn Fn()>
    };

    ToolSidebar {
        widget: panel,
        refresh,
    }
}

fn panel_snapshot(state: &Arc<Mutex<VideoEditState>>) -> PanelSnapshot {
    let guard = state.lock().unwrap();
    let mut kind_counts = [0usize; 3];
    for mask in &guard.redactions {
        kind_counts[kind_index(mask.kind)] += 1;
    }
    let requested_filter = guard.redact.mask_filter;
    // A filter whose kind has no masks left falls back to All, so the list is
    // never stuck empty behind a hidden segment.
    let mask_filter = match requested_filter.kind() {
        Some(kind) if kind_counts[kind_index(kind)] == 0 => RedactionKindFilter::All,
        _ => requested_filter,
    };
    let range = guard.redact.selected.and_then(|index| {
        let mask = guard.redactions.get(index)?;
        if mask.kind != RedactionKind::Manual {
            return None;
        }
        let span = mask.spans.first()?;
        Some(RangeSnapshot {
            start: span.start,
            end: span.end,
            playhead: guard.source_playhead(),
            frame_rate: guard.metadata.export_frame_rate(),
            duration: guard.metadata.duration_seconds,
        })
    });
    let has_masks = !guard.redactions.is_empty();
    PanelSnapshot {
        has_video: guard.has_source_video(),
        scanning: redaction_scanning(&guard),
        scan_requested: guard.redact.scan_requested,
        scanned: guard.redact.scanned,
        drawing: guard.redact.drawing,
        can_undo: guard.redact.can_undo(),
        notice: guard.redact.notice.clone(),
        mask_filter,
        kind_counts,
        has_masks,
        range,
    }
}

pub(super) fn select_redaction(
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    index: usize,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
) {
    pause_playback();
    let target = {
        let mut guard = state.lock().unwrap();
        if index >= guard.redactions.len() {
            return;
        }
        guard.redact.selected = Some(index);
        guard.selected_tool = EditorTool::Redact;
        guard.set_add_zoom_tool(false);
        first_visible_target(&guard, index)
    };
    if let Some((composition, source)) = target {
        state.lock().unwrap().playhead_seconds = composition.max(0.0);
        if let Some(player) = media.borrow().as_ref() {
            player.seek((source.max(0.0) * 1_000_000.0) as i64);
        }
    }
    on_change();
}

/// Select a lane group: the sidebar list filters to its masks and the
/// playhead moves to its start. The first mask stands in for the group so the
/// preview keeps its existing single-mask focus and the list shows a row as
/// current.
pub(super) fn select_redaction_group(
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    group: RedactionGroup,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
) {
    pause_playback();
    let target = {
        let mut guard = state.lock().unwrap();
        guard.redact.selected_group = Some((group.start, group.end));
        guard.redact.selected = group.masks.iter().copied().min();
        guard.selected_tool = EditorTool::Redact;
        guard.set_add_zoom_tool(false);
        super::timeline_card::composition_time_to_source(&guard, group.start)
    };
    if let Some(source) = target {
        state.lock().unwrap().playhead_seconds = group.start.max(0.0);
        if let Some(player) = media.borrow().as_ref() {
            player.seek((source.max(0.0) * 1_000_000.0) as i64);
        }
    }
    on_change();
}

pub(super) fn first_visible_target(state: &VideoEditState, index: usize) -> Option<(f64, f64)> {
    first_visible_in_slots(state, index, &state.placed_segment_slots())
}

pub(super) fn first_visible_in_slots(
    state: &VideoEditState,
    index: usize,
    slots: &[(usize, f64, f64, f64)],
) -> Option<(f64, f64)> {
    let mask = state.redactions.get(index)?;
    for &(segment, composition, start, end) in slots {
        let speed = state.segment_speed(segment);
        let first = mask.spans.partition_point(|span| span.end <= start);
        if let Some(span) = mask.spans.get(first).filter(|span| span.start < end) {
            let source = span.start.max(start);
            return Some((composition + (source - start) / speed, source));
        }
    }
    None
}

fn manual_interval_valid(start: f64, end: f64, frame_rate: f64, duration: f64) -> bool {
    if !start.is_finite() || !end.is_finite() || start < 0.0 || start >= end {
        return false;
    }
    let frame = 1.0 / frame_rate;
    if frame.is_finite() && frame > 0.0 && duration >= frame {
        end - start >= frame
    } else {
        true
    }
}

fn adjust_manual_boundary(
    state: Arc<Mutex<VideoEditState>>,
    move_start: bool,
    on_change: Rc<dyn Fn()>,
) {
    let changed = {
        let mut guard = state.lock().unwrap();
        if redaction_scanning(&guard) {
            return;
        }
        let Some(index) = guard.redact.selected else {
            return;
        };
        let playhead = guard.source_playhead();
        let frame_rate = guard.metadata.export_frame_rate();
        let duration = guard.metadata.duration_seconds;
        let valid = guard
            .redactions
            .get(index)
            .filter(|mask| mask.kind == RedactionKind::Manual)
            .and_then(|mask| mask.spans.first())
            .is_some_and(|span| {
                if move_start {
                    manual_interval_valid(playhead, span.end, frame_rate, duration)
                } else {
                    manual_interval_valid(span.start, playhead, frame_rate, duration)
                }
            });
        if !valid {
            return;
        }
        guard.record_redaction_edit();
        if let Some(span) = guard
            .redactions
            .get_mut(index)
            .filter(|mask| mask.kind == RedactionKind::Manual)
            .and_then(|mask| mask.spans.first_mut())
        {
            if move_start {
                span.start = playhead;
            } else {
                span.end = playhead;
            }
        }
        guard.redact.notice = None;
        true
    };
    if changed {
        on_change();
    }
}

/// The list filter a mode card stands for: the masks of the kinds its scan
/// covers.
fn scan_result_filter(targets: ScanTargets) -> RedactionKindFilter {
    match (targets.faces, targets.text) {
        (true, false) => RedactionKindFilter::Face,
        (false, true) => RedactionKindFilter::Text,
        _ => RedactionKindFilter::All,
    }
}

/// Start a redaction scan from either the toolbar or the sidebar, reusing the
/// masks a finished scan already produced. Only the requested kinds that have
/// not been scanned yet run; when every requested kind is done, the request
/// just filters the list instead of scanning the video again.
pub(super) fn request_redaction_scan(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
    targets: ScanTargets,
) {
    let remaining = {
        let mut guard = state.lock().unwrap();
        if !guard.has_source_video() || redaction_scanning(&guard) {
            return;
        }
        guard.selected_tool = EditorTool::Redact;
        guard.set_add_zoom_tool(false);
        let remaining = remaining_scan_targets(targets, guard.redact.scanned);
        // The list follows the card the user picked, whether its masks come
        // from a finished scan or from the one about to start.
        let filter = scan_result_filter(targets);
        guard.redact.mask_filter = filter;
        guard.redact.selected_group = None;
        if let Some(index) = guard.redact.selected {
            if guard
                .redactions
                .get(index)
                .is_some_and(|mask| !filter.includes(mask.kind))
            {
                guard.redact.selected = None;
            }
        }
        if remaining.is_none() {
            guard.redact.drawing = false;
            let has_masks = guard.redactions.iter().any(|mask| match mask.kind {
                RedactionKind::Face => targets.faces,
                RedactionKind::Text => targets.text,
                RedactionKind::Manual => false,
            });
            if !has_masks {
                guard.redact.notice = Some(RedactionNotice::Empty);
            }
        }
        remaining
    };
    match remaining {
        Some(remaining) => {
            start_redaction_scan(state, on_change, pause_playback, remaining, targets);
        }
        None => on_change(),
    }
}

/// Start a redaction scan from either the toolbar or the sidebar. The worker
/// reports progress and hits through a channel, and one poll loop owns every
/// write back into the session so a scan started from either place behaves the
/// same and stays cancellable. `targets` may be narrower than `requested` when
/// the rest of the request was already scanned; the busy card follows
/// `requested` while the status line follows `targets`.
pub(super) fn start_redaction_scan(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
    pause_playback: PausePlayback,
    targets: ScanTargets,
    requested: ScanTargets,
) {
    let (path, duration, cancel) = {
        let mut guard = state.lock().unwrap();
        if !guard.has_source_video() || redaction_scanning(&guard) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        guard.redact.scan = Some(cancel.clone());
        guard.redact.scan_targets = Some(targets);
        guard.redact.scan_requested = Some(requested);
        guard.redact.scan_fraction = 0.0;
        guard.redact.scan_hits.clear();
        guard.redact.scan_frame = None;
        guard.redact.scan_found = (0, 0);
        guard.redact.scan_end = None;
        guard.redact.revealed_at = None;
        guard.redact.drawing = false;
        guard.redact.notice = None;
        (
            guard.metadata.path.clone(),
            guard.metadata.duration_seconds,
            cancel,
        )
    };
    pause_playback();
    let progress = Arc::new(Mutex::new((
        0.0_f64,
        Vec::<ScanHit>::new(),
        None::<ScanFrame>,
    )));
    let (sender, receiver) = mpsc::channel();
    let worker_cancel = cancel.clone();
    let worker_progress = progress.clone();
    std::thread::spawn(move || {
        let result = scan_redactions(
            &path,
            duration,
            targets,
            &worker_cancel,
            |fraction, hits, frame| {
                if let Ok(mut progress) = worker_progress.lock() {
                    progress.0 = fraction.clamp(0.0, 1.0);
                    progress.1.extend_from_slice(hits);
                    // Only the newest frame is kept: the preview never needs
                    // to replay stale ones.
                    if frame.is_some() {
                        progress.2 = frame;
                    }
                }
            },
        )
        .map_err(|error| error.to_string());
        let _ = sender.send(result);
    });
    on_change();

    glib::timeout_add_local(Duration::from_millis(80), move || {
        let active = {
            let guard = state.lock().unwrap();
            guard
                .redact
                .scan
                .as_ref()
                .is_some_and(|scan| Arc::ptr_eq(scan, &cancel))
        };
        if !active {
            cancel.store(true, Ordering::Relaxed);
            return glib::ControlFlow::Break;
        }
        let (fraction, new_hits, frame) = match progress.lock() {
            Ok(mut progress) => (
                progress.0,
                std::mem::take(&mut progress.1),
                progress.2.take(),
            ),
            Err(_) => (0.0, Vec::new(), None),
        };
        {
            let mut guard = state.lock().unwrap();
            if guard
                .redact
                .scan
                .as_ref()
                .is_some_and(|scan| Arc::ptr_eq(scan, &cancel))
            {
                guard.redact.scan_fraction = fraction.clamp(0.0, 1.0);
                guard.redact.scan_hits.extend(new_hits);
                if let Some(frame) = frame {
                    // The scanner publishes distinct confirmed track counts
                    // with each frame; the raw hit stream would count one
                    // face once per sampled frame.
                    guard.redact.scan_found = (frame.counts.faces, frame.counts.texts);
                    guard.redact.scan_frame = Some(frame);
                }
            }
        }
        on_change();
        match receiver.try_recv() {
            Ok(result) => {
                {
                    let mut guard = state.lock().unwrap();
                    if guard
                        .redact
                        .scan
                        .as_ref()
                        .is_some_and(|scan| Arc::ptr_eq(scan, &cancel))
                    {
                        let ended = Instant::now();
                        guard.redact.scan = None;
                        guard.redact.scan_targets = None;
                        guard.redact.scan_requested = None;
                        guard.redact.scan_fraction = 1.0;
                        match result {
                            Ok(report) => {
                                let empty = report.masks.is_empty();
                                let text_failed = report.warning.is_some();
                                guard.apply_scan_result(targets, report.masks);
                                // A failed text pass still keeps the faces it
                                // found, so only the face scan counts as
                                // finished and the text scan stays available.
                                guard.redact.scanned.faces |= targets.faces;
                                guard.redact.scanned.text |= targets.text && !text_failed;
                                guard.redact.notice = Some(match (empty, report.warning) {
                                    (true, Some(warning)) => RedactionNotice::Failed(warning),
                                    (false, Some(warning)) => {
                                        RedactionNotice::ReadyWithWarning(warning)
                                    }
                                    (false, None) => RedactionNotice::Ready,
                                    (true, None) => RedactionNotice::Empty,
                                });
                                guard.redact.scan_end = Some(ScanEnd {
                                    at: ended,
                                    cancelled: false,
                                });
                                if !empty {
                                    // Hold the final scan frame for its lock,
                                    // then cross-fade back before the reveal
                                    // starts on the live frame.
                                    let animations = gtk4::Settings::default()
                                        .map_or(true, |settings| {
                                            settings.is_gtk_enable_animations()
                                        });
                                    let delay = if animations {
                                        Duration::from_secs_f64(
                                            SCAN_DONE_HOLD_SECONDS + SCAN_DONE_FADE_SECONDS,
                                        )
                                    } else {
                                        Duration::ZERO
                                    };
                                    guard.redact.revealed_at = Some(ended + delay);
                                }
                            }
                            Err(error) => {
                                guard.redact.notice = Some(if cancel.load(Ordering::Relaxed) {
                                    RedactionNotice::Cancelled
                                } else {
                                    RedactionNotice::Failed(error)
                                });
                                guard.redact.scan_end = Some(ScanEnd {
                                    at: ended,
                                    cancelled: true,
                                });
                            }
                        }
                    }
                }
                on_change();
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                {
                    let mut guard = state.lock().unwrap();
                    if guard
                        .redact
                        .scan
                        .as_ref()
                        .is_some_and(|scan| Arc::ptr_eq(scan, &cancel))
                    {
                        guard.redact.scan = None;
                        guard.redact.scan_targets = None;
                        guard.redact.scan_requested = None;
                        guard.redact.notice =
                            Some(RedactionNotice::Failed(t("Scan did not finish")));
                        guard.redact.scan_end = Some(ScanEnd {
                            at: Instant::now(),
                            cancelled: true,
                        });
                    }
                }
                on_change();
                glib::ControlFlow::Break
            }
        }
    });
}

pub(super) fn cancel_redaction_scan(state: Arc<Mutex<VideoEditState>>, on_change: Rc<dyn Fn()>) {
    {
        let mut guard = state.lock().unwrap();
        guard.redact.cancel_scan();
        guard.redact.scan_targets = None;
        guard.redact.scan_requested = None;
        guard.redact.notice = Some(RedactionNotice::Cancelled);
    }
    on_change();
}

pub(super) fn redaction_scanning(state: &VideoEditState) -> bool {
    state.redact.scan.is_some() || state.redact.scan_targets.is_some()
}

pub(super) struct RedactionStyleControls {
    pub(super) widget: GtkBox,
    pub(super) refresh: Rc<dyn Fn()>,
}

/// The three-way mask style and its strength, shared by the toolbar menu and
/// the sidebar so both edit the one look the preview and the exporter read.
pub(super) fn build_redaction_style_controls(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) -> RedactionStyleControls {
    let root = GtkBox::new(Orientation::Vertical, 6);
    root.add_css_class("recording-editor-redact-style-controls");
    root.set_hexpand(true);

    let label = Label::new(Some(&t("Style")));
    label.add_css_class("recording-editor-redact-style-label");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::Word);
    root.append(&label);

    let modes = GtkBox::new(Orientation::Horizontal, 0);
    modes.add_css_class("recording-editor-zoom-mode");
    modes.add_css_class("recording-editor-redact-style-mode");
    modes.set_homogeneous(true);
    let pixelate = style_toggle(&t("Pixelate"));
    let blur = style_toggle(&t("Blur"));
    let solid = style_toggle(&t("Solid"));
    blur.set_group(Some(&pixelate));
    solid.set_group(Some(&pixelate));
    modes.append(&pixelate);
    modes.append(&blur);
    modes.append(&solid);
    root.append(&modes);

    let strength = FillSlider::new_with_value_text(&t("Strength"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    strength.set_range(0.0, 1.0);
    strength.set_increments(0.01, 0.05);
    root.append(&strength.widget());

    for (button, style) in [
        (pixelate.clone(), RedactionStyle::Pixelate),
        (blur.clone(), RedactionStyle::Blur),
        (solid.clone(), RedactionStyle::Solid),
    ] {
        button.connect_clicked({
            let state = state.clone();
            let on_change = on_change.clone();
            move |_| {
                state.lock().unwrap().redaction_look.style = style;
                on_change();
            }
        });
    }

    let syncing = Rc::new(Cell::new(false));
    strength.connect_value_changed({
        let state = state.clone();
        let on_change = on_change.clone();
        let syncing = syncing.clone();
        move |scale| {
            if syncing.get() {
                return;
            }
            state.lock().unwrap().redaction_look.strength = scale.value().clamp(0.0, 1.0);
            on_change();
        }
    });

    let refresh = {
        let state = state.clone();
        let syncing = syncing.clone();
        Rc::new(move || {
            let (style, value) = {
                let guard = state.lock().unwrap();
                (
                    guard.redaction_look.style,
                    guard.redaction_look.strength.clamp(0.0, 1.0),
                )
            };
            syncing.set(true);
            if (strength.value() - value).abs() > 1e-6 {
                strength.set_value(value);
            }
            syncing.set(false);
            for (button, is_active) in [
                (&pixelate, style == RedactionStyle::Pixelate),
                (&blur, style == RedactionStyle::Blur),
                (&solid, style == RedactionStyle::Solid),
            ] {
                if button.is_active() != is_active {
                    button.set_active(is_active);
                }
            }
        }) as Rc<dyn Fn()>
    };
    refresh();

    RedactionStyleControls {
        widget: root,
        refresh,
    }
}

/// A mode button's total horizontal padding in the shared CSS.
const MODE_BUTTON_PADDING: f64 = 12.0;

/// The width a full-width row gets inside the panel: its allocation, or before
/// the first one the sidebar less the body and section padding.
fn content_width(row: &GtkBox) -> f64 {
    let width = f64::from(row.allocated_width());
    if width > 1.0 {
        width
    } else {
        f64::from(TOOL_SIDEBAR_WIDTH) - 28.0 - 24.0
    }
}

/// A button caption that shrinks to an ellipsis instead of setting a minimum
/// width from its text. The full wording stays in the tooltip.
fn caption_label(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.5);
    label
}

fn caption_button(text: &str) -> Button {
    let button = Button::new();
    button.set_child(Some(&caption_label(text)));
    button.set_tooltip_text(Some(text));
    button
}

fn caption_toggle(text: &str) -> ToggleButton {
    let button = ToggleButton::new();
    button.set_child(Some(&caption_label(text)));
    button.set_tooltip_text(Some(text));
    button
}

fn style_toggle(label: &str) -> ToggleButton {
    let button = caption_toggle(label);
    button.add_css_class("recording-editor-zoom-mode-btn");
    button.set_hexpand(true);
    button.set_has_frame(false);
    button
}

/// Which slot a mask kind occupies in [`PanelSnapshot::kind_counts`].
fn kind_index(kind: RedactionKind) -> usize {
    match kind {
        RedactionKind::Face => 0,
        RedactionKind::Text => 1,
        RedactionKind::Manual => 2,
    }
}

/// Show a kind filter's count only when the segmented row can hold the wider
/// labels; otherwise fall back to the bare kind name.
fn kind_filter_counts_fit(filter: &GtkBox, segments: &[(&str, usize, bool)]) -> bool {
    let available = content_width(filter) - 6.0;
    // The segments share the row equally, so the widest one decides.
    let mut widest = 0.0f64;
    let mut shown = 0usize;
    for (label, count, can_count) in segments {
        if *can_count && *count == 0 {
            continue;
        }
        let text = if *can_count {
            format!("{label} {count}")
        } else {
            (*label).to_string()
        };
        widest = widest.max(pango_text_width(filter, &text) + MODE_BUTTON_PADDING);
        shown += 1;
    }
    widest * shown as f64 <= available
}

fn set_kind_filter_label(button: &ToggleButton, label: &str, count: usize, show_count: bool) {
    let text = if show_count && count > 0 {
        format!("{label} {count}")
    } else {
        label.to_string()
    };
    // The caption was built as a child label with an ellipsis, so update that
    // label rather than `set_label`, which would replace it and drop the
    // ellipsis.
    let Some(child) = button.child() else {
        return;
    };
    let Ok(caption) = child.downcast::<Label>() else {
        return;
    };
    if caption.text() != text.as_str() {
        caption.set_text(&text);
        button.set_tooltip_text(Some(&text));
    }
}

/// Width of `text` in the editor's sidebar type, measured through `widget`.
fn pango_text_width(widget: &impl IsA<gtk4::Widget>, text: &str) -> f64 {
    let context = widget.create_pango_context();
    let layout = gtk4::pango::Layout::new(&context);
    let mut description = gtk4::pango::FontDescription::new();
    description.set_family(crate::typography::UI_FONT_FAMILY);
    description.set_absolute_size(13.0 * f64::from(gtk4::pango::SCALE));
    description.set_weight(gtk4::pango::Weight::Medium);
    layout.set_font_description(Some(&description));
    layout.set_text(text);
    let (_, logical) = layout.extents();
    f64::from(logical.width()) / f64::from(gtk4::pango::SCALE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::VideoMetadata;
    use crate::recording::editor::redaction::{RedactionMask, RedactionRect, RedactionSpan};

    fn metadata() -> VideoMetadata {
        VideoMetadata {
            path: PathBuf::from("/tmp/redaction-panel-test.mp4"),
            duration_seconds: 10.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 1024,
            has_audio: false,
            frame_rate: 30.0,
        }
    }

    fn state() -> Arc<Mutex<VideoEditState>> {
        Arc::new(Mutex::new(VideoEditState::new(metadata())))
    }

    fn mask(kind: RedactionKind, start: f64, end: f64) -> RedactionMask {
        RedactionMask {
            kind,
            spans: vec![RedactionSpan {
                start,
                end,
                rect: RedactionRect {
                    left: 0.1,
                    top: 0.1,
                    right: 0.4,
                    bottom: 0.4,
                },
            }],
        }
    }

    fn pump_events(iterations: usize) {
        let context = glib::MainContext::default();
        for _ in 0..iterations {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn every_redaction_state_fits_the_sidebar_width() {
        let Some(widths) = crate::test_support::with_gtk(|| {
            crate::recording::editor::ui_support::install_recording_editor_css();

            let window = gtk4::Window::new();
            window.set_default_size(TOOL_SIDEBAR_WIDTH, 800);
            let shell = GtkBox::new(Orientation::Horizontal, 0);
            // The section's card padding is scoped to the tools column, so the
            // measured layout has to carry that ancestor class.
            shell.add_css_class("recording-editor-tools-column");
            window.set_child(Some(&shell));
            window.present();

            let mut results = Vec::new();
            let mut measure = |name: &'static str, state: Arc<Mutex<VideoEditState>>| {
                while let Some(child) = shell.first_child() {
                    shell.remove(&child);
                }
                let panel = build_redaction_panel(state, Rc::new(|| {}), Rc::new(|| {}));
                (panel.refresh)();
                shell.append(&panel.widget);
                // The section opens through a 120 ms revealer; while it slides
                // in, its child contributes no size, so give the animation
                // time before measuring the settled layout.
                pump_events(25);
                (panel.refresh)();
                pump_events(2);
                // The panel must not ask for more than the sidebar even when
                // the window has room to give, and its content must fit the
                // width it is then handed.
                let (_, natural, _, _) = panel.widget.measure(Orientation::Horizontal, -1);
                let content = panel
                    .widget
                    .last_child()
                    .and_downcast::<ScrolledWindow>()
                    .and_then(|scroll| scroll.child())
                    .and_then(|viewport| viewport.first_child())
                    .expect("the panel scrolls its body");
                let (minimum, _, _, _) = content.measure(Orientation::Horizontal, -1);
                eprintln!("{name}: panel natural {natural}px, content minimum {minimum}px");
                results.push((name, natural, minimum));
            };

            let idle = state();
            measure("idle", idle);

            let scanning = state();
            {
                let mut guard = scanning.lock().unwrap();
                guard.redact.scan_requested = Some(ScanTargets {
                    faces: true,
                    text: true,
                });
                guard.redact.scan_targets = Some(ScanTargets {
                    faces: true,
                    text: true,
                });
            }
            measure("scanning for faces and private text", scanning);

            let masks = state();
            {
                let mut guard = masks.lock().unwrap();
                for _ in 0..500 {
                    guard.redactions.push(mask(RedactionKind::Face, 1.0, 2.0));
                }
                guard.redactions.push(mask(RedactionKind::Text, 1.0, 2.0));
                guard.redactions.push(mask(RedactionKind::Manual, 1.0, 2.0));
                // Only the text mask is listed, so the row set stays small
                // while every segment carries a large count.
                guard.redact.mask_filter = RedactionKindFilter::Text;
            }
            measure("large kind counts", masks);

            let grouped = state();
            {
                let mut guard = grouped.lock().unwrap();
                guard.redactions.push(mask(RedactionKind::Face, 1.0, 2.0));
                guard.redactions.push(mask(RedactionKind::Text, 1.0, 2.0));
                guard.redactions.push(mask(RedactionKind::Manual, 1.0, 2.0));
                guard.redact.selected_group = Some((1.0, 2.0));
            }
            measure("selected group", grouped);

            let manual = state();
            {
                let mut guard = manual.lock().unwrap();
                guard.redactions.push(mask(RedactionKind::Face, 1.0, 2.0));
                guard.redactions.push(mask(RedactionKind::Text, 1.0, 2.0));
                guard.redactions.push(mask(RedactionKind::Manual, 1.0, 2.0));
                guard.redact.selected = Some(2);
            }
            measure("selected manual mask", manual);

            let notice = state();
            notice.lock().unwrap().redact.notice =
                Some(RedactionNotice::ReadyWithWarning(format!(
                    "{} A deliberately long warning that has to wrap inside the sidebar instead of widening it.",
                    "Review the detected masks before exporting."
                )));
            measure("long notice", notice);

            window.destroy();
            results
        }) else {
            eprintln!("skipping: no display available");
            return;
        };

        for (name, natural, minimum) in widths {
            assert!(
                natural <= TOOL_SIDEBAR_WIDTH && minimum <= TOOL_SIDEBAR_WIDTH,
                "{name}: the panel asks for {natural}px and its content needs {minimum}px, over the {TOOL_SIDEBAR_WIDTH}px sidebar"
            );
        }
    }
}
