//! The Redact panel: the scan, the masks it found, and the look they are
//! drawn with.
//!
//! The panel is a view over the timeline. It reads the scan in flight, the
//! masks and their selection from the timeline, and every control writes
//! straight back through it, so the preview and the export cover the same
//! pixels.

use super::redaction_modes::RedactionMode;
use super::side_panel::{panel_body, panel_header, webcam_section};
use super::timeline::Timeline;
use crate::capture::editor::window::icon_names;
use crate::i18n::t;
use crate::recording::editor::redaction::{
    redaction_group_kind_phrase, redaction_group_timecode, RedactionKindFilter, RedactionLook,
    RedactionNotice, RedactionStyle, ScanTargets,
};
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Image, Label, Orientation, PolicyType, Scale, ScrolledWindow,
    ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// A notice as the panel last showed it: its text and the detail the tooltip
/// carries, so an unchanged outcome is not written again on every repaint.
type NoticeCopy = (String, Option<String>);

/// What the built mask rows depend on: the document, the group the list is
/// filtered to, the kind filter, and the rows themselves.
type RowsKey = (
    Option<PathBuf>,
    Option<Vec<usize>>,
    RedactionKindFilter,
    Vec<(usize, String, String)>,
);

/// Build the Redact panel: the scan and its outcome, the mask list, and the
/// hand-drawn mask's boundaries. Returns the panel and its refresh.
pub(super) fn build_redact_panel(scale: f64, timeline: Timeline) -> (GtkBox, Rc<dyn Fn()>) {
    let px = |value: f64| (value * scale).round() as i32;
    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let body = panel_body();
    let syncing = Rc::new(Cell::new(false));

    // One section holds the whole panel, in the Linux editor's order.
    let section = webcam_section(scale, &t("Redact"), true);
    let description = hint(&t(
        "Scans run on this device. Review the video before sharing.",
    ));
    section.body.append(&description);

    // Style: the three-way look and its strength.
    let style_controls = GtkBox::new(Orientation::Vertical, px(6.0));
    style_controls.add_css_class("recording-editor-redact-style-controls");
    style_controls.set_hexpand(true);
    let style_label = Label::new(Some(&t("Style")));
    style_label.add_css_class("recording-editor-redact-style-label");
    style_label.set_xalign(0.0);
    style_label.set_wrap(true);
    style_label.set_wrap_mode(gtk4::pango::WrapMode::Word);
    style_controls.append(&style_label);
    let style_row = GtkBox::new(Orientation::Horizontal, 0);
    style_row.add_css_class("recording-editor-zoom-mode");
    style_row.add_css_class("recording-editor-redact-style-mode");
    style_row.set_homogeneous(true);
    let pixelate = style_toggle(&t("Pixelate"));
    let blur = style_toggle(&t("Blur"));
    let solid = style_toggle(&t("Solid"));
    blur.set_group(Some(&pixelate));
    solid.set_group(Some(&pixelate));
    for button in [&pixelate, &blur, &solid] {
        style_row.append(button);
    }
    for (button, style) in [
        (pixelate.clone(), RedactionStyle::Pixelate),
        (blur.clone(), RedactionStyle::Blur),
        (solid.clone(), RedactionStyle::Solid),
    ] {
        button.connect_toggled({
            let timeline = timeline.clone();
            let syncing = syncing.clone();
            move |button| {
                if !button.is_active() || syncing.get() {
                    return;
                }
                // The strength belongs to the look, not to the style button,
                // so the choice keeps whatever the slider already set.
                let strength = timeline.redaction_panel_state().look.strength;
                timeline.set_redaction_look(RedactionLook { style, strength });
            }
        });
    }
    style_controls.append(&style_row);

    let strength_row = GtkBox::new(Orientation::Horizontal, px(8.0));
    strength_row.set_hexpand(true);
    let strength_label = hint(&t("Strength"));
    strength_label.set_hexpand(false);
    let strength = Scale::with_range(Orientation::Horizontal, 0.0, 1.0, 0.05);
    strength.add_css_class("recording-editor-redact-strength");
    strength.set_hexpand(true);
    strength.set_draw_value(false);
    strength.set_valign(Align::Center);
    strength.set_tooltip_text(Some(&t("Redaction strength")));
    strength.set_value(
        timeline
            .redaction_panel_state()
            .look
            .strength
            .clamp(0.0, 1.0),
    );
    strength.connect_value_changed({
        let timeline = timeline.clone();
        let syncing = syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let style = timeline.redaction_panel_state().look.style;
            timeline.set_redaction_look(RedactionLook {
                style,
                strength: slider.value().clamp(0.0, 1.0),
            });
        }
    });
    strength_row.append(&strength_label);
    strength_row.append(&strength);
    style_controls.append(&strength_row);
    section.body.append(&style_controls);

    // The four mode cards: three scans and the hand-drawn mask.
    let mode_cards = super::redaction_modes::build_mode_cards({
        let timeline = timeline.clone();
        Rc::new(move |mode| {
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
                    let state = timeline.redaction_panel_state();
                    if state.scanning || !state.has_video {
                        return;
                    }
                    timeline.set_redaction_drawing(!state.drawing);
                    return;
                }
            };
            timeline.request_redaction_scan(targets);
        })
    });
    section.body.append(&mode_cards.widget);

    let scan_row = GtkBox::new(Orientation::Horizontal, px(8.0));
    scan_row.set_hexpand(true);
    scan_row.set_visible(false);
    let scan_status = hint(&t("Scanning…"));
    scan_status.set_valign(Align::Center);
    let cancel_scan = caption_button(&t("Cancel scan"));
    cancel_scan.add_css_class("recording-editor-zoom-reset");
    cancel_scan.set_valign(Align::Center);
    scan_row.append(&scan_status);
    scan_row.append(&cancel_scan);
    section.body.append(&scan_row);
    cancel_scan.connect_clicked({
        let timeline = timeline.clone();
        move |_| timeline.cancel_redaction_scan()
    });

    // The notice carries the scan's outcome, or the draw tool's instruction
    // while it is armed.
    let notice_row = GtkBox::new(Orientation::Horizontal, px(8.0));
    notice_row.set_hexpand(true);
    notice_row.set_visible(false);
    let notice = hint("");
    notice.set_valign(Align::Center);
    let scan_again = caption_button(&t("Scan again"));
    scan_again.add_css_class("recording-editor-zoom-reset");
    scan_again.set_valign(Align::Center);
    scan_again.set_visible(false);
    notice_row.append(&notice);
    notice_row.append(&scan_again);
    section.body.append(&notice_row);
    scan_again.connect_clicked({
        let timeline = timeline.clone();
        move |_| {
            // The scan only runs the kinds that have not finished yet, so a
            // repeat is cheap the second time.
            let scanned = timeline.redaction_panel_state().scanned;
            timeline.start_redaction_scan(scanned, scanned);
        }
    });

    let undo = caption_button(&t("Undo mask change"));
    undo.add_css_class("recording-editor-zoom-reset");
    undo.set_halign(Align::Start);
    section.body.append(&undo);
    undo.connect_clicked({
        let timeline = timeline.clone();
        move |_| {
            timeline.undo_redaction_edit();
        }
    });

    let empty = hint(&t("No masks yet. Scan for private content or draw a mask."));
    empty.set_visible(false);
    section.body.append(&empty);

    // Kind filter: a compact segmented control. All is always present; a kind
    // only appears while it has masks.
    let kind_filter = GtkBox::new(Orientation::Horizontal, 0);
    kind_filter.add_css_class("recording-editor-zoom-mode");
    kind_filter.add_css_class("recording-editor-redact-style-mode");
    kind_filter.set_homogeneous(true);
    kind_filter.set_hexpand(true);
    kind_filter.set_visible(false);
    let all_filter = style_toggle(&t("All"));
    let face_filter = style_toggle(&t("Faces"));
    let text_filter = style_toggle(&t("Text"));
    let drawn_filter = style_toggle(&t("Drawn"));
    face_filter.set_group(Some(&all_filter));
    text_filter.set_group(Some(&all_filter));
    drawn_filter.set_group(Some(&all_filter));
    all_filter.set_active(true);
    for button in [&all_filter, &face_filter, &text_filter, &drawn_filter] {
        kind_filter.append(button);
    }
    for (button, filter) in [
        (all_filter.clone(), RedactionKindFilter::All),
        (face_filter.clone(), RedactionKindFilter::Face),
        (text_filter.clone(), RedactionKindFilter::Text),
        (drawn_filter.clone(), RedactionKindFilter::Manual),
    ] {
        button.connect_toggled({
            let timeline = timeline.clone();
            let syncing = syncing.clone();
            move |button| {
                if !button.is_active() || syncing.get() {
                    return;
                }
                timeline.set_redaction_filter(filter);
            }
        });
    }
    section.body.append(&kind_filter);

    // The group header: the range on one line with the way back to every
    // mask, and the group's counts on the next so neither is ellipsized.
    let group_header = GtkBox::new(Orientation::Vertical, px(2.0));
    group_header.set_hexpand(true);
    group_header.set_visible(false);
    let group_top = GtkBox::new(Orientation::Horizontal, px(6.0));
    group_top.set_hexpand(true);
    let group_range = hint("");
    let show_all = caption_button(&t("Show all"));
    show_all.add_css_class("recording-editor-zoom-reset");
    show_all.set_has_frame(false);
    show_all.set_valign(Align::Center);
    group_top.append(&group_range);
    group_top.append(&show_all);
    group_header.append(&group_top);
    let group_phrase = hint("");
    group_header.append(&group_phrase);
    section.body.append(&group_header);
    show_all.connect_clicked({
        let timeline = timeline.clone();
        move |_| timeline.clear_redaction_group()
    });

    let rows = GtkBox::new(Orientation::Vertical, px(4.0));
    rows.set_hexpand(true);
    section.body.append(&rows);

    let range_row = GtkBox::new(Orientation::Horizontal, px(8.0));
    range_row.set_hexpand(true);
    range_row.set_homogeneous(true);
    range_row.set_visible(false);
    let start_at = caption_button(&t("Start at playhead"));
    start_at.add_css_class("recording-editor-zoom-mode-btn");
    let end_at = caption_button(&t("End at playhead"));
    end_at.add_css_class("recording-editor-zoom-mode-btn");
    range_row.append(&start_at);
    range_row.append(&end_at);
    section.body.append(&range_row);
    start_at.connect_clicked({
        let timeline = timeline.clone();
        move |_| {
            timeline.adjust_redaction_boundary(true);
        }
    });
    end_at.connect_clicked({
        let timeline = timeline.clone();
        move |_| {
            timeline.adjust_redaction_boundary(false);
        }
    });
    body.append(&section.root);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-zoom-scroll");
    scroll.add_css_class("video-editor-side-scroll");
    // External, not Never: Never passes the content's natural width up, so the
    // tool column grew whenever a wider row appeared. The content fills the
    // column instead, and a test keeps its minimum width inside it.
    scroll.set_policy(PolicyType::External, PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&body));
    panel.append(&panel_header(&t("Redact")));
    panel.append(&scroll);

    let buttons: Rc<RefCell<Vec<Button>>> = Rc::new(RefCell::new(Vec::new()));
    let indices: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let removes: Rc<RefCell<Vec<Button>>> = Rc::new(RefCell::new(Vec::new()));
    let rows_key: Rc<RefCell<Option<RowsKey>>> = Rc::new(RefCell::new(None));
    let last_notice: Rc<RefCell<Option<NoticeCopy>>> = Rc::new(RefCell::new(None));
    let last_strength = Rc::new(Cell::new(-1.0));

    let refresh: Rc<dyn Fn()> = {
        let timeline = timeline.clone();
        let syncing = syncing.clone();
        let rows = rows.clone();
        let buttons = buttons.clone();
        let indices = indices.clone();
        let removes = removes.clone();
        let rows_key = rows_key.clone();
        let last_notice = last_notice.clone();
        let last_strength = last_strength.clone();
        let pixelate = pixelate.clone();
        let blur = blur.clone();
        let solid = solid.clone();
        let strength = strength.clone();
        let set_mode_active = mode_cards.set_active.clone();
        let set_mode_busy = mode_cards.set_busy.clone();
        let set_modes_sensitive = mode_cards.set_sensitive.clone();
        let scan_row = scan_row.clone();
        let scan_status = scan_status.clone();
        let notice_row = notice_row.clone();
        let notice = notice.clone();
        let scan_again = scan_again.clone();
        let undo = undo.clone();
        let kind_filter = kind_filter.clone();
        let all_filter = all_filter.clone();
        let face_filter = face_filter.clone();
        let text_filter = text_filter.clone();
        let drawn_filter = drawn_filter.clone();
        let group_header = group_header.clone();
        let group_range = group_range.clone();
        let group_phrase = group_phrase.clone();
        let empty = empty.clone();
        let range_row = range_row.clone();
        let start_at = start_at.clone();
        let end_at = end_at.clone();
        Rc::new(move || {
            let state = timeline.redaction_panel_state();
            let key: RowsKey = (
                state.path.clone(),
                state.group.as_ref().map(|group| group.masks.clone()),
                state.mask_filter,
                state
                    .rows
                    .iter()
                    .map(|row| (row.index, row.title.clone(), row.range.clone()))
                    .collect(),
            );
            if rows_key.borrow().as_ref() != Some(&key) {
                while let Some(child) = rows.first_child() {
                    rows.remove(&child);
                }
                buttons.borrow_mut().clear();
                indices.borrow_mut().clear();
                removes.borrow_mut().clear();
                for row in &state.rows {
                    rebuild_row(&rows, &buttons, &indices, &removes, row, &timeline);
                }
                *rows_key.borrow_mut() = Some(key);
            }

            syncing.set(true);
            for (button, style) in [
                (&pixelate, RedactionStyle::Pixelate),
                (&blur, RedactionStyle::Blur),
                (&solid, RedactionStyle::Solid),
            ] {
                let active = state.look.style == style;
                if button.is_active() != active {
                    button.set_active(active);
                }
            }
            let value = state.look.strength.clamp(0.0, 1.0);
            if (last_strength.get() - value).abs() > 1e-6 {
                strength.set_value(value);
                last_strength.set(value);
            }

            // The card a running scan was started from shows the busy line;
            // the draw card is ringed while the draw tool is armed.
            let busy = state
                .scan_requested
                .map(|targets| match (targets.faces, targets.text) {
                    (true, true) => RedactionMode::Everything,
                    (true, false) => RedactionMode::Faces,
                    _ => RedactionMode::PrivateText,
                })
                .filter(|_| state.scanning);
            set_mode_busy(busy);
            set_mode_active(if state.drawing {
                Some(RedactionMode::Draw)
            } else {
                busy
            });
            set_modes_sensitive(state.has_video && !state.scanning);

            scan_row.set_visible(state.scanning);
            let status = scan_status_text(state.scan_targets);
            if scan_status.text() != status.as_str() {
                scan_status.set_text(&status);
            }

            // The scan row above carries the live status and the cancel action,
            // so the notice is left to the outcome; an armed draw tool takes
            // the row over with its own instruction.
            let shown = if state.scanning {
                None
            } else if state.drawing {
                Some((
                    t("Drag over the area you want to cover. Esc cancels."),
                    None,
                ))
            } else {
                state.notice.as_ref().map(notice_text)
            };
            if last_notice.borrow().as_ref() != shown.as_ref() {
                match shown.as_ref() {
                    Some((text, detail)) => {
                        notice.set_text(text);
                        notice.set_tooltip_text(detail.as_deref());
                        notice.set_visible(true);
                    }
                    None => {
                        notice.set_visible(false);
                        notice.set_tooltip_text(None);
                    }
                }
                *last_notice.borrow_mut() = shown.clone();
            }
            let notice_visible = shown.is_some();
            // A finished scan can be run again on demand, but not while one is
            // running or a mask is being drawn.
            let scan_again_visible = !state.scanning
                && !state.drawing
                && state.has_video
                && (state.scanned.faces || state.scanned.text);
            scan_again.set_visible(scan_again_visible);
            notice_row.set_visible(notice_visible || scan_again_visible);

            undo.set_sensitive(state.can_undo && !state.scanning);

            // Kind filter: a segment only appears while its kind has masks, so
            // the row never offers a list it would leave empty.
            kind_filter.set_visible(state.has_masks);
            let counts = state.kind_counts;
            face_filter.set_visible(counts[0] > 0);
            text_filter.set_visible(counts[1] > 0);
            drawn_filter.set_visible(counts[2] > 0);
            // Counts go in the labels only when the row has room for them.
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
            for (button, filter) in [
                (&all_filter, RedactionKindFilter::All),
                (&face_filter, RedactionKindFilter::Face),
                (&text_filter, RedactionKindFilter::Text),
                (&drawn_filter, RedactionKindFilter::Manual),
            ] {
                let active = state.mask_filter == filter;
                if button.is_active() != active {
                    button.set_active(active);
                }
            }

            match state.group.as_ref() {
                Some(group) => {
                    let range = format!(
                        "{} · {}–{}",
                        t("Group"),
                        redaction_group_timecode(group.start),
                        redaction_group_timecode(group.end),
                    );
                    if group_range.text() != range.as_str() {
                        group_range.set_text(&range);
                    }
                    let phrase = redaction_group_kind_phrase(group);
                    if group_phrase.text() != phrase.as_str() {
                        group_phrase.set_text(&phrase);
                    }
                    group_header.set_visible(true);
                }
                None => group_header.set_visible(false),
            }

            empty.set_visible(state.rows.is_empty() && !state.has_masks);

            let highlighted = "recording-editor-zoom-chip-active";
            let order = indices.borrow();
            for (position, button) in buttons.borrow().iter().enumerate() {
                let selected = order.get(position).copied() == state.selected;
                if selected != button.has_css_class(highlighted) {
                    if selected {
                        button.add_css_class(highlighted);
                    } else {
                        button.remove_css_class(highlighted);
                    }
                }
            }
            for button in removes.borrow().iter() {
                let sensitive = !state.scanning;
                if button.is_sensitive() != sensitive {
                    button.set_sensitive(sensitive);
                }
            }

            match state.range.as_ref() {
                Some(range) => {
                    range_row.set_visible(true);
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
                    start_at.set_sensitive(!state.scanning && start_valid);
                    end_at.set_sensitive(!state.scanning && end_valid);
                }
                None => range_row.set_visible(false),
            }
            syncing.set(false);
        })
    };

    (panel, refresh)
}

/// One mask in the list: the row that selects it and the button that removes
/// it.
fn rebuild_row(
    rows: &GtkBox,
    buttons: &Rc<RefCell<Vec<Button>>>,
    indices: &Rc<RefCell<Vec<usize>>>,
    removes: &Rc<RefCell<Vec<Button>>>,
    row: &super::timeline::RedactionRowState,
    timeline: &Timeline,
) {
    let line = GtkBox::new(Orientation::Horizontal, 4);
    line.set_hexpand(true);

    let select = Button::new();
    select.add_css_class("recording-editor-zoom-mode-btn");
    select.set_has_frame(false);
    select.set_hexpand(true);
    let copy = GtkBox::new(Orientation::Vertical, 0);
    copy.set_hexpand(true);
    copy.set_valign(Align::Center);
    let title = Label::new(Some(&row.title));
    title.set_xalign(0.0);
    title.set_wrap(true);
    title.set_wrap_mode(gtk4::pango::WrapMode::Word);
    copy.append(&title);
    if !row.range.is_empty() {
        let range = Label::new(Some(&row.range));
        range.add_css_class("recording-editor-zoom-hint");
        range.set_xalign(0.0);
        range.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        copy.append(&range);
    }
    select.set_child(Some(&copy));
    let index = row.index;
    select.connect_clicked({
        let timeline = timeline.clone();
        move |_| timeline.select_redaction(Some(index))
    });
    line.append(&select);

    let remove = Button::new();
    remove.set_has_frame(false);
    remove.set_tooltip_text(Some(&t("Remove mask")));
    remove.set_valign(Align::Center);
    let icon = Image::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    icon.set_pixel_size(14);
    remove.set_child(Some(&icon));
    remove.connect_clicked({
        let timeline = timeline.clone();
        move |_| {
            timeline.delete_redaction(index);
        }
    });
    line.append(&remove);

    rows.append(&line);
    buttons.borrow_mut().push(select);
    indices.borrow_mut().push(row.index);
    removes.borrow_mut().push(remove);
}

/// The running scan's status, worded by the detectors it is running.
fn scan_status_text(targets: Option<ScanTargets>) -> String {
    match targets {
        Some(ScanTargets {
            faces: true,
            text: true,
        }) => t("Scanning for faces and private text…"),
        Some(ScanTargets {
            faces: true,
            text: false,
        }) => t("Scanning for faces…"),
        Some(ScanTargets {
            faces: false,
            text: true,
        }) => t("Scanning for private text…"),
        Some(ScanTargets {
            faces: false,
            text: false,
        })
        | None => t("Scanning…"),
    }
}

/// A mode button's total horizontal padding in the shared CSS.
const MODE_BUTTON_PADDING: f64 = 12.0;

/// A segmented-control toggle whose caption ellipsizes instead of setting a
/// minimum width; the full wording stays in the tooltip.
fn style_toggle(text: &str) -> ToggleButton {
    let button = ToggleButton::new();
    let label = Label::new(Some(text));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.5);
    button.set_child(Some(&label));
    button.set_tooltip_text(Some(text));
    button.add_css_class("recording-editor-zoom-mode-btn");
    button.set_hexpand(true);
    button.set_has_frame(false);
    button
}

/// Show a kind filter's count only when the segmented row can hold the wider
/// labels; otherwise fall back to the bare kind name.
fn kind_filter_counts_fit(filter: &GtkBox, segments: &[(&str, usize, bool)]) -> bool {
    let available = f64::from(filter.allocated_width()) - 6.0;
    if available <= 0.0 {
        return false;
    }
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
    // Update the child label rather than `set_label`, which would replace it
    // and drop the ellipsis.
    let Some(Ok(caption)) = button.child().map(|child| child.downcast::<Label>()) else {
        return;
    };
    if caption.text() != text.as_str() {
        caption.set_text(&text);
        button.set_tooltip_text(Some(&text));
    }
}

/// Width of `text` in the panel's segmented type, measured through `widget`.
fn pango_text_width(widget: &impl IsA<gtk4::Widget>, text: &str) -> f64 {
    let layout = widget.create_pango_layout(Some(text));
    let (_, logical) = layout.extents();
    f64::from(logical.width()) / f64::from(gtk4::pango::SCALE)
}

/// A scan outcome as the notice row words it, with the detail its tooltip
/// keeps.
fn notice_text(notice: &RedactionNotice) -> (String, Option<String>) {
    match notice {
        RedactionNotice::Cancelled => (t("Scan cancelled."), None),
        RedactionNotice::Empty => (
            t("Nothing private found. Draw a mask for anything the scan missed."),
            None,
        ),
        RedactionNotice::Ready => (t("Review the detected masks before exporting."), None),
        RedactionNotice::ReadyWithWarning(warning) => (
            format!(
                "{} {}",
                t("Review the detected masks before exporting."),
                t("The private text scan failed, so only faces were masked.")
            ),
            Some(warning.clone()),
        ),
        RedactionNotice::Failed(error) => (t("Scan failed. Try again."), Some(error.clone())),
    }
}

/// Whether a hand-drawn mask can keep `start..end`: both ends real, a start at
/// or after the beginning, and at least one frame of coverage when the
/// recording has a usable frame rate.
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

/// A hint that wraps inside the tool column instead of widening it.
fn hint(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("recording-editor-zoom-hint");
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::Word);
    label.set_xalign(0.0);
    label.set_max_width_chars(34);
    label.set_hexpand(true);
    label
}

/// A button caption that shrinks to an ellipsis instead of setting a minimum
/// width from its text. The full wording stays in the tooltip.
fn caption_button(text: &str) -> Button {
    let button = Button::new();
    let label = Label::new(Some(text));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.5);
    button.set_child(Some(&label));
    button.set_tooltip_text(Some(text));
    button
}

#[cfg(test)]
mod tests {
    use super::{build_redact_panel, manual_interval_valid};
    use crate::recording::editor::redaction::{RedactionRect, ScanTargets};
    use gtk4::prelude::*;
    use gtk4::{Box as GtkBox, Orientation, ScrolledWindow};
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn pump_events(iterations: usize) {
        let context = gtk4::glib::MainContext::default();
        for _ in 0..iterations {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A one-second recording, so the panel has a document to read masks from.
    fn sample_video() -> Option<PathBuf> {
        let directory =
            std::env::temp_dir().join(format!("apexshot-redact-panel-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).ok()?;
        let source = directory.join("clip.mp4");
        let ffmpeg = crate::recording::editor::ffmpeg::ffmpeg_executable();
        let mut command = crate::utils::hidden_command(&ffmpeg);
        command.args(["-y", "-hide_banner", "-loglevel", "error"]);
        command.args(["-f", "lavfi", "-i"]);
        command.arg("testsrc=size=320x240:rate=30:duration=1");
        command.args(["-pix_fmt", "yuv420p", "-c:v", "libx264"]);
        command.arg(&source);
        command.stdout(std::process::Stdio::null());
        command.stderr(std::process::Stdio::null());
        let generated = command.status();
        if generated.is_ok_and(|status| status.success()) && source.is_file() {
            Some(source)
        } else {
            None
        }
    }

    #[test]
    fn every_redaction_state_fits_the_sidebar_width() {
        let Some(source) = sample_video() else {
            crate::test_support::skip_without_media(
                "skipping the redact panel width test: ffmpeg is unavailable",
            );
            return;
        };
        let Some(widths) = crate::test_support::with_gtk(move || {
            super::super::ui_support::install_recording_editor_css();
            super::super::side_panel::install_css();
            let scale = crate::platform::ui_scale();
            let column = super::super::side_panel::TOOL_COLUMN_WIDTH;
            let width = (f64::from(column) * scale).round() as i32;

            let window = gtk4::ApplicationWindow::new(&crate::test_support::test_app());
            let canvas = gtk4::AspectFrame::new(0.5, 0.5, 1.0, false);
            let timeline = super::super::timeline::build(
                &window,
                &canvas,
                scale,
                false,
                super::super::cursor::CursorModel::new(),
                super::super::webcam::WebcamModel::new(Rc::new(|| {})),
                super::super::background::Background::default(),
                Rc::new(Cell::new(None)),
            );
            timeline.set_document(Some(source.as_path()));

            let shell = GtkBox::new(Orientation::Horizontal, 0);
            // The section padding is scoped to the tools column, so the measured
            // layout has to carry that ancestor class.
            shell.add_css_class("recording-editor-tools-column");
            shell.set_size_request(width, -1);
            window.set_child(Some(&shell));
            window.present();

            let mut results = Vec::new();
            let mut measure = |name: &'static str| {
                while let Some(child) = shell.first_child() {
                    shell.remove(&child);
                }
                let (panel, refresh) = build_redact_panel(scale, timeline.clone());
                refresh();
                shell.append(&panel);
                // The Style section opens through a 120 ms revealer; while it
                // slides in its child contributes no size.
                pump_events(20);
                refresh();
                pump_events(2);
                let (_, natural, _, _) = panel.measure(Orientation::Horizontal, -1);
                let content = panel
                    .last_child()
                    .and_downcast::<ScrolledWindow>()
                    .and_then(|scroll| scroll.child())
                    .and_then(|viewport| viewport.first_child())
                    .expect("the panel scrolls its body");
                let content_minimum = content.measure(Orientation::Horizontal, -1).0;
                eprintln!("{name}: panel natural {natural}px, content minimum {content_minimum}px");
                results.push((name, natural, content_minimum));
            };

            measure("empty");

            timeline.set_redaction_drawing(true);
            assert!(
                timeline.commit_manual_redaction(RedactionRect {
                    left: 0.1,
                    top: 0.1,
                    right: 0.4,
                    bottom: 0.4,
                }),
                "a drawn mask lands on the document"
            );
            measure("masks present");

            timeline.start_redaction_scan(
                ScanTargets {
                    faces: true,
                    text: true,
                },
                ScanTargets {
                    faces: true,
                    text: true,
                },
            );
            measure("scanning");
            timeline.cancel_redaction_scan();

            window.destroy();
            results
        }) else {
            return;
        };

        let scale = crate::platform::ui_scale();
        let column = super::super::side_panel::TOOL_COLUMN_WIDTH;
        let width = (f64::from(column) * scale).round() as i32;
        for (name, natural, minimum) in widths {
            assert!(
                natural <= width && minimum <= width,
                "{name}: the panel needs {natural}px and its content {minimum}px over {width}px"
            );
        }
    }

    #[test]
    fn the_manual_interval_test_keeps_one_frame() {
        let frame = 1.0 / 30.0;
        assert!(
            manual_interval_valid(0.0, frame, 30.0, 10.0),
            "one frame is a mask"
        );
        assert!(
            !manual_interval_valid(1.0, 1.0, 30.0, 10.0),
            "zero length is no mask"
        );
        assert!(
            !manual_interval_valid(-frame, 1.0, 30.0, 10.0),
            "a negative start is no mask"
        );
    }
}
