use crate::capture::editor::ui_support::{ui_px, ui_px_f, ui_px_i};
use gtk4::glib;
use gtk4::{
    prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, DrawingArea, Grid,
    Justification, Label, Orientation, Overlay, PolicyType, Popover, ScrolledWindow, TextView,
    ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;

use crate::capture::editor::ui_support::EDITOR_TOP_CHROME_HEIGHT;
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionEffectTransformTiming, MotionTextAlignment, MotionTextCoordinateSpace, MotionTextScope,
    DEFAULT_MOTION_DURATION_SECONDS, DEFAULT_MOTION_TEXT_CANVAS_WIDTH,
    DEFAULT_MOTION_TEXT_LETTER_SPACING, DEFAULT_MOTION_TEXT_LINE_SPACING,
    DEFAULT_MOTION_TEXT_POS_X, DEFAULT_MOTION_TEXT_POS_Y, DEFAULT_MOTION_TEXT_SIZE,
    DEFAULT_MOTION_TEXT_TRANSITION_SECONDS, DEFAULT_MOTION_TEXT_TYPEWRITER_SECONDS,
    DEFAULT_MOTION_ZOOM, MAX_MOTION_DURATION_SECONDS, MAX_MOTION_TEXT_LETTER_SPACING,
    MAX_MOTION_TEXT_LINE_SPACING, MAX_MOTION_TEXT_OUTLINE, MAX_MOTION_TEXT_ROTATION,
    MAX_MOTION_TEXT_SIZE, MAX_MOTION_TEXT_TRANSITION_SECONDS, MAX_MOTION_ZOOM,
    MIN_MOTION_DURATION_SECONDS, MIN_MOTION_TEXT_LETTER_SPACING, MIN_MOTION_TEXT_LINE_SPACING,
    MIN_MOTION_TEXT_ROTATION, MIN_MOTION_TEXT_SIZE, MIN_MOTION_TEXT_TRANSITION_SECONDS,
    MIN_MOTION_TEXT_WIDTH, MIN_MOTION_TRANSITION_SECONDS, MIN_MOTION_ZOOM,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;

use super::super::icon_names::custom::{EDIT_UNDO_RTL_SYMBOLIC, EDIT_UNDO_SYMBOLIC};
use super::super::studio_mark::StudioMark;
use super::anchor_pad::MotionAnchorPad;
use super::appearance::build_motion_appearance_panel;
use super::appearance_tabs::{panel_line_icon, panel_text_tab, panel_text_tabs};
use super::controls::hierarchy::MotionHierarchy;
use super::parts::{
    MotionModeParts, MotionModeShellParts, MotionPanelParts, MotionSharedControlParts,
    MotionTextControlParts, MotionTimelineParts, MotionTransformControlParts,
};
use super::position_pad::MotionPositionPad;
use super::text_pad::MotionTextPad;
use super::typography::{MotionFontPicker, MotionTextColorPicker};
use super::widgets::{
    angle_slider_row, ease_preset_timing, format_duration_label, perspective_slider_row,
    position_slider_row, span_slider_row, spring_preset_timing, timing_curve_icon,
};
use super::word_styler::MotionWordStyler;
use super::MotionSession;

/// The frame button beside Motion in the canvas's floating bar: a shape at
/// the frame's aspect and its ratio, opening the still Appearance panel's
/// frame picker in a popover above the bar.
fn build_frame_button(session: &super::MotionSession, preview: &DrawingArea) -> Button {
    use crate::recording::editor::model::MotionFramePreset;

    let button = Button::new();
    button.set_has_frame(false);
    button.set_focusable(false);
    button.add_css_class("editor-footer-zoom-button");
    button.add_css_class("editor-mode-label-button");
    button.add_css_class("editor-frame-chip-button");
    button.set_tooltip_text(Some(&t("Frame size")));
    let chip = GtkBox::new(Orientation::Horizontal, 8);
    let aspect = Rc::new(Cell::new(16.0_f64 / 9.0));
    let shape = DrawingArea::new();
    shape.set_content_width(ui_px(20.0));
    shape.set_content_height(ui_px(14.0));
    shape.set_valign(Align::Center);
    shape.set_can_target(false);
    shape.set_draw_func({
        let aspect = aspect.clone();
        move |area, cr, width, height| {
            let (w, h) = (f64::from(width), f64::from(height));
            let ratio = aspect.get().clamp(0.4, 2.5);
            let (box_w, box_h) = if ratio >= w / h {
                (w - 2.0, (w - 2.0) / ratio)
            } else {
                ((h - 2.0) * ratio, h - 2.0)
            };
            let (x, y) = ((w - box_w) / 2.0, (h - box_h) / 2.0);
            let radius = 2.5_f64.min(box_w / 2.0).min(box_h / 2.0);
            cr.new_sub_path();
            cr.arc(x + box_w - radius, y + radius, radius, -FRAC_PI_2, 0.0);
            cr.arc(
                x + box_w - radius,
                y + box_h - radius,
                radius,
                0.0,
                FRAC_PI_2,
            );
            cr.arc(x + radius, y + box_h - radius, radius, FRAC_PI_2, PI);
            cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
            cr.close_path();
            let color = area.color();
            cr.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()) * 0.35,
            );
            cr.fill_preserve().ok();
            cr.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()),
            );
            cr.set_line_width(ui_px_f(1.5));
            cr.stroke().ok();
        }
    });
    let label = Label::new(Some(&t("Original")));
    chip.append(&shape);
    chip.append(&label);
    button.set_child(Some(&chip));

    let popover = Popover::new();
    popover.add_css_class("editor-popover");
    popover.add_css_class("editor-frame-popover");
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Top);
    popover.set_parent(&button);
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(540)
        .min_content_width(320)
        .build();
    scroll.add_css_class("editor-frame-popover-scroll");
    popover.set_child(Some(&scroll));
    // The picker shown last; the panel hands over a new one when it rebuilds.
    let installed: Rc<RefCell<Option<GtkBox>>> = Rc::new(RefCell::new(None));
    button.connect_clicked({
        let session = session.clone();
        let popover = popover.clone();
        move |button| {
            let Some(picker) = session.frame_picker() else {
                return;
            };
            let stale = installed.borrow().as_ref() != Some(&picker);
            if stale {
                scroll.set_child(Some(&picker));
                installed.replace(Some(picker.clone()));
            }
            // Centre the popover on the whole floating bar, not just this
            // button at its left end.
            if let Some(bounds) = button.parent().and_then(|bar| bar.compute_bounds(button)) {
                popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round() as i32,
                    bounds.height().round() as i32,
                )));
            }
            popover.popup();
            // A popover focuses its first field when it opens; keep the focus
            // on the picker itself so nothing is being typed into.
            glib::idle_add_local_once(move || {
                picker.grab_focus();
            });
        }
    });

    // Follow the frame: the ratio for a preset, the size for a custom frame,
    // and the export's own shape for the shape.
    let previous = Cell::new(None);
    button.add_tick_callback({
        let preview = preview.downgrade();
        let session = session.clone();
        move |_, _| {
            let (preset, background_revision) = {
                let runtime = session.runtime.borrow();
                (runtime.motion.frame.preset, runtime.background_revision)
            };
            let size = session.source_state.borrow().as_ref().map(|source| {
                let state = source.lock().unwrap();
                let (width, height) = state.export_dimensions(state.source_upscale);
                (f64::from(width), f64::from(height))
            });
            let key = Some((preset, size, background_revision));
            if previous.replace(key) == key {
                return glib::ControlFlow::Continue;
            }
            // The shared picker queues the static canvas. Refresh the mapped
            // Motion surface too, including custom dimensions.
            if let Some(preview) = preview.upgrade() {
                preview.queue_draw();
            }
            let text = match (preset, size) {
                (MotionFramePreset::Standard, _) => t("Original"),
                (MotionFramePreset::Custom, Some((width, height))) => {
                    format!("{width:.0}\u{00d7}{height:.0}")
                }
                (MotionFramePreset::Custom, None) => t("Custom"),
                (preset, _) => preset.ratio_label().to_string(),
            };
            label.set_text(&text);
            if let Some((width, height)) = size {
                aspect.set(width / height.max(1.0));
                shape.queue_draw();
            }
            glib::ControlFlow::Continue
        }
    });
    button
}

pub(in crate::capture::editor::window) fn build_motion_mode(
    window: &ApplicationWindow,
    prefers_dark: bool,
    background_padding: f64,
) -> (MotionModeParts, MotionSession) {
    let session = MotionSession::new(prefers_dark, background_padding);

    let static_toolbar = GtkBox::new(Orientation::Horizontal, 0);
    static_toolbar.add_css_class("editor-toolbar");
    static_toolbar.set_halign(Align::Center);
    static_toolbar.set_valign(Align::Start);

    let static_btn = Button::with_label(&t("Static"));
    static_btn.set_has_frame(false);
    static_btn.set_focusable(false);
    static_btn.add_css_class("editor-tool-button");
    static_btn.add_css_class("editor-mode-label-button");
    static_btn.set_tooltip_text(Some(&t("Switch to Static")));
    static_toolbar.append(&static_btn);

    let motion_btn = Button::new();
    let motion_label = GtkBox::new(Orientation::Horizontal, 6);
    motion_label.append(&Label::new(Some(&t("Motion"))));
    motion_btn.set_child(Some(&motion_label));
    motion_btn.set_has_frame(false);
    motion_btn.set_focusable(false);
    motion_btn.add_css_class("editor-footer-zoom-button");
    motion_btn.add_css_class("editor-mode-label-button");
    motion_btn.set_tooltip_text(Some(&t("Switch to Motion")));

    let preview = DrawingArea::new();
    let frame_btn = build_frame_button(&session, &preview);

    // The same frame chip rides on the Static pill too: the bottom pill
    // hides in Motion, so without this the frame size would be unreachable
    // there. Both chips open the same picker and follow the same frame.
    let static_frame_btn = build_frame_button(&session, &preview);
    let static_divider = GtkBox::new(Orientation::Vertical, 0);
    static_divider.add_css_class("editor-floating-motion-divider");
    static_divider.set_valign(Align::Center);
    static_toolbar.append(&static_divider);
    static_toolbar.append(&static_frame_btn);

    preview.set_hexpand(true);
    preview.set_vexpand(true);
    preview.add_css_class("editor-canvas");
    preview.add_css_class("editor-motion-preview");
    // Reserve overlay chrome in GTK layout, not in renderer coordinates. This
    // keeps Position and Zoom Anchor math independent of the surrounding UI.
    preview.set_margin_top(ui_px_i(EDITOR_TOP_CHROME_HEIGHT));
    preview.set_margin_start(ui_px(64.0));
    preview.set_margin_end(ui_px(64.0));

    let timeline = super::super::motion_timeline::build_motion_timeline(session.runtime.clone());

    let preview_backdrop = DrawingArea::new();
    preview_backdrop.set_hexpand(true);
    preview_backdrop.set_vexpand(true);
    preview_backdrop.set_can_target(false);
    preview_backdrop.set_draw_func(move |_, context, width, height| {
        crate::capture::editor::render::draw_canvas_checkerboard_background(
            context,
            width,
            height,
            None,
            !prefers_dark,
        );
    });

    let preview_shell = Overlay::new();
    preview_shell.set_hexpand(true);
    preview_shell.set_vexpand(true);
    preview_shell.set_child(Some(&preview_backdrop));
    preview_shell.add_overlay(&preview);
    preview_shell.set_clip_overlay(&preview, true);
    let (history, undo_btn, redo_btn) =
        super::super::toolbar::build_history_group(EDIT_UNDO_SYMBOLIC, EDIT_UNDO_RTL_SYMBOLIC);
    preview_shell.add_overlay(&super::super::chrome::floating_history(&history));

    let page = GtkBox::new(Orientation::Vertical, 0);
    page.set_hexpand(true);
    page.set_vexpand(true);
    page.set_focusable(true);
    page.add_css_class("editor-motion-page");
    page.append(&preview_shell);

    let duration_value = Label::new(Some(&format_duration_label(
        DEFAULT_MOTION_DURATION_SECONDS,
    )));
    duration_value.add_css_class("editor-inspector-title");
    duration_value.set_xalign(0.0);

    let duration_slider = FillSlider::new_with_value_text(&t("Total duration"), |value, _, _| {
        format_duration_label(value)
    });
    duration_slider.set_range(MIN_MOTION_DURATION_SECONDS, MAX_MOTION_DURATION_SECONDS);
    duration_slider.set_increments(0.5, 1.0);
    duration_slider.set_value(DEFAULT_MOTION_DURATION_SECONDS);

    let inspector = GtkBox::new(Orientation::Vertical, 14);
    inspector.add_css_class("editor-inspector-placeholder-shell");
    inspector.add_css_class("editor-motion-inspector");
    inspector.add_css_class("editor-motion-tool-page");
    inspector.set_hexpand(false);
    inspector.set_vexpand(true);
    let clip_hint = Label::new(Some(&t(
        "Click a clip to edit it, or an empty lane spot to add a move or text",
    )));
    clip_hint.add_css_class("editor-select-inspector-hint");
    clip_hint.set_wrap(true);
    clip_hint.set_xalign(0.0);
    clip_hint.set_max_width_chars(22);
    clip_hint.set_visible(false);
    inspector.append(&clip_hint);

    // Motion's left sidebar is the video editor's layer hierarchy: Enter and
    // Exit bookend the list of motion clips, and choosing one swaps this page
    // for that clip's settings.
    let hierarchy = MotionHierarchy::new();
    inspector.append(&hierarchy.root);
    let motion_add_btn = Button::with_label(&t("+ Add Motion"));
    motion_add_btn.set_has_frame(false);
    motion_add_btn.add_css_class("editor-motion-add-button");
    motion_add_btn.set_halign(Align::Center);
    hierarchy.append_motion_action(&motion_add_btn);

    let clip_box = GtkBox::new(Orientation::Vertical, 10);
    clip_box.set_hexpand(true);
    // The camera sidebar owns the visible layout controls and timing.
    // Keep the backing transform controls for inspector synchronization.
    let transform_section = motion_settings_section("Transform");
    // Zoom preview first: it shows the live thumbnail and the anchor the
    // Scale/Intensity values below act around, so the three read as one zoom
    // control instead of two disconnected ones.
    let anchor_pad = MotionAnchorPad::new();
    transform_section.append(&anchor_pad.widget());
    let scale_slider =
        FillSlider::new_with_value_text(&t("Scale"), |value, _, _| format!("{value:.1}x"));
    scale_slider.set_range(MIN_MOTION_ZOOM, MAX_MOTION_ZOOM);
    scale_slider.set_increments(0.1, 0.5);
    scale_slider.set_value(DEFAULT_MOTION_ZOOM);
    let inspector_syncing = Rc::new(Cell::new(false));
    transform_section.append(&scale_slider.widget());

    let (intensity_header, intensity_value, intensity_slider) =
        span_slider_row(&t("Intensity"), 1.0, 0.0, 1.0);
    transform_section.append(&intensity_header);
    transform_section.append(&intensity_slider.widget());

    let rotation_section = motion_settings_section("Rotation & Perspective");
    let (yaw_header, yaw_value, yaw_slider) = angle_slider_row(&t("Yaw"), 8.0);
    rotation_section.append(&yaw_header);
    rotation_section.append(&yaw_value);
    rotation_section.append(&yaw_slider.widget());

    let (pitch_header, pitch_value, pitch_slider) = angle_slider_row(&t("Pitch"), 0.0);
    rotation_section.append(&pitch_header);
    rotation_section.append(&pitch_slider.widget());
    let (roll_header, roll_value, roll_slider) = angle_slider_row(&t("Roll"), 0.0);
    rotation_section.append(&roll_header);
    rotation_section.append(&roll_slider.widget());

    let (perspective_value, perspective_slider) = perspective_slider_row(0.18);

    let position_section = motion_settings_section("Position");
    position_section.add_css_class("editor-motion-position-section");
    let position_pad = MotionPositionPad::new();
    position_section.append(&position_pad.widget());
    let (pos_x_header, pos_x_value, pos_x_slider) = position_slider_row(&t("X"), 0.0);
    position_section.append(&pos_x_header);
    position_section.append(&pos_x_slider.widget());
    let (pos_y_header, pos_y_value, pos_y_slider) = position_slider_row(&t("Y"), 0.0);
    position_section.append(&pos_y_header);
    position_section.append(&pos_y_slider.widget());

    let timing_section = motion_settings_section("Timing");
    // Duration is the one control both families share, so it sits at the top.
    let ease_value = Label::new(Some("1200ms"));
    ease_value.set_visible(false);
    let ease_slider = FillSlider::new_with_value_text(&t("Move duration"), |value, _, _| {
        format!("{:.2}s", value / 1000.0)
    });
    ease_slider.set_range(
        MIN_MOTION_TRANSITION_SECONDS * 1000.0,
        MAX_MOTION_DURATION_SECONDS * 1000.0,
    );
    ease_slider.set_increments(20.0, 100.0);
    ease_slider.set_value(1200.0);
    timing_section.append(&ease_value);
    let duration_row = GtkBox::new(Orientation::Horizontal, 6);
    duration_row.add_css_class("editor-duration-row");
    let fit_duration = ToggleButton::new();
    fit_duration.set_tooltip_text(Some(&t("Fit transition to clip duration")));
    fit_duration.set_has_frame(false);
    fit_duration.add_css_class("editor-duration-fit-button");
    fit_duration.set_valign(Align::Center);
    fit_duration.set_child(Some(&panel_line_icon(|cr| {
        // A double-headed arrow between the clip's start and end stops.
        cr.move_to(2.0, 5.5);
        cr.line_to(2.0, 12.5);
        cr.move_to(16.0, 5.5);
        cr.line_to(16.0, 12.5);
        cr.move_to(4.5, 9.0);
        cr.line_to(13.5, 9.0);
        cr.move_to(6.5, 7.0);
        cr.line_to(4.5, 9.0);
        cr.line_to(6.5, 11.0);
        cr.move_to(11.5, 7.0);
        cr.line_to(13.5, 9.0);
        cr.line_to(11.5, 11.0);
    })));
    ease_slider.widget().set_hexpand(true);
    duration_row.append(&ease_slider.widget());
    duration_row.append(&fit_duration);
    timing_section.append(&duration_row);

    let row = GtkBox::new(Orientation::Horizontal, 0);
    row.add_css_class("editor-border-corner-row");
    row.set_homogeneous(true);
    let base = MotionEffectTransformTiming::default();
    let mut timing_kind_buttons = Vec::new();
    let mut first: Option<ToggleButton> = None;
    for (label, timing) in [
        ("Smooth", ease_preset_timing(0, base)),
        ("Spring", spring_preset_timing(1, base)),
        ("Glide", ease_preset_timing(1, base)),
        ("Bounce", spring_preset_timing(2, base)),
    ] {
        let button = timing_mode_button(&t(label), timing);
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            first = Some(button.clone());
        }
        row.append(&button);
        timing_kind_buttons.push((timing, button));
    }
    timing_section.append(&row);
    clip_box.append(&timing_section);
    hierarchy.append_detail(&clip_box);

    let composition_section = motion_settings_section("Composition");
    composition_section.add_css_class("editor-motion-composition-section");
    duration_value.set_visible(false);
    composition_section.append(&duration_value);
    composition_section.append(&duration_slider.widget());
    let blur_value = Label::new(Some("0%"));
    let blur_slider = FillSlider::new(&t("Motion blur"));
    blur_slider.set_range(0.0, 1.0);
    blur_slider.set_increments(0.01, 0.1);
    blur_slider.set_value(0.0);
    composition_section.append(&blur_slider.widget());
    let blur_shutter_value = Label::new(Some("180°"));
    let blur_shutter_slider =
        FillSlider::new_with_value_text(&t("Blur shutter"), |value, _, _| format!("{value:.0}°"));
    blur_shutter_slider.set_range(0.0, 360.0);
    blur_shutter_slider.set_increments(5.0, 15.0);
    blur_shutter_slider.set_value(180.0);
    composition_section.append(&blur_shutter_slider.widget());
    hierarchy.append_main(&composition_section);

    // Text is its own tool page rather than a section that appears inside
    // Move: the panel used to swap between Move and Text depending on what
    // the timeline had selected, which made the controls hard to find. As a
    // sibling of Motion/Appearance/Watermark it is reachable whether or not
    // anything is selected, and it is the page a text clip reveals.
    let text_box = GtkBox::new(Orientation::Vertical, 10);
    text_box.add_css_class("editor-inspector-placeholder-shell");
    text_box.add_css_class("editor-motion-inspector");
    text_box.add_css_class("editor-motion-tool-page");
    // The page's scrolled contents carry the shell's right inset themselves,
    // so the thin scrollbar they show sits in that inset instead of over the
    // controls.
    text_box.add_css_class("editor-text-panel");
    text_box.set_hexpand(false);
    text_box.set_vexpand(true);
    let text_title = Label::new(Some(&t("Content")));
    text_title.add_css_class("editor-inspector-title");
    text_title.set_xalign(0.0);
    // Hidden while the empty state shows; the sync reveals it with the editor,
    // and it heads the Content group.
    text_title.set_visible(false);
    // Empty state: the page is reachable with nothing selected, so it offers
    // the same add action the timeline does instead of a blank panel.
    let text_empty_box = GtkBox::new(Orientation::Vertical, 10);
    text_empty_box.set_vexpand(true);
    text_empty_box.set_valign(Align::Center);
    text_empty_box.set_margin_end(ui_px(16.0));
    let text_empty_glyph = Label::new(Some("Aa"));
    text_empty_glyph.add_css_class("editor-text-empty-glyph");
    text_empty_glyph.set_halign(Align::Center);
    text_empty_box.append(&text_empty_glyph);
    let text_empty_subtitle =
        Label::new(Some(&t("Select a text clip, or add one at the playhead")));
    text_empty_subtitle.add_css_class("editor-text-empty-subtitle");
    text_empty_subtitle.set_hexpand(true);
    text_empty_subtitle.set_xalign(0.5);
    text_empty_subtitle.set_justify(Justification::Center);
    text_empty_subtitle.set_wrap(true);
    text_empty_subtitle.set_max_width_chars(28);
    text_empty_box.append(&text_empty_subtitle);
    let text_add_btn = Button::with_label(&t("+ Add Text"));
    text_add_btn.set_has_frame(false);
    text_add_btn.add_css_class("editor-text-add-button");
    text_add_btn.set_halign(Align::Center);
    text_empty_box.append(&text_add_btn);
    text_box.append(&text_empty_box);

    let text_editor_box = GtkBox::new(Orientation::Vertical, 14);
    text_editor_box.set_margin_end(ui_px(16.0));
    let text_content_section = GtkBox::new(Orientation::Vertical, 8);
    text_content_section.add_css_class("editor-motion-settings-section");
    text_content_section.append(&text_title);
    let mut text_views = Vec::new();

    for role in 0..3 {
        let view = TextView::new();
        view.add_css_class("editor-motion-content-text");
        view.set_wrap_mode(gtk4::WrapMode::WordChar);
        view.set_accepts_tab(false);
        view.set_hexpand(true);
        view.set_left_margin(12);
        view.set_right_margin(12);
        view.set_top_margin(10);
        view.set_bottom_margin(10);
        view.buffer().set_enable_undo(true);
        view.set_tooltip_text(Some(&t("Type your text; press Enter for a new line")));
        // The field grows with the wrapped text instead of clipping it inside
        // a fixed-height scroller; there must be no scrollbars or scroll
        // effects on the text preview.
        let field = GtkBox::new(Orientation::Vertical, 0);
        field.add_css_class("editor-motion-content-field");
        field.add_css_class(&format!("editor-motion-text-field-{role}"));
        field.append(&view);
        view.connect_map(|view| {
            let view = view.clone();
            glib::idle_add_local_once(move || {
                view.queue_resize();
                if let Some(field) = view.parent() {
                    field.queue_resize();
                }
            });
        });
        text_views.push(view);
        text_content_section.append(&field);
    }

    let text_new_btn = Button::with_label(&t("+ New text"));
    text_new_btn.set_has_frame(false);
    text_new_btn.add_css_class("editor-text-new-button");
    text_new_btn.set_halign(Align::Start);
    text_content_section.append(&text_new_btn);

    // This is distinct from Typography's per-text size.
    let text_size_all_slider = FillSlider::new_with_value_text(&t("Text size"), |value, _, _| {
        format!("{:.0}%", value * 100.0)
    });
    text_size_all_slider.set_range(MIN_MOTION_TEXT_SIZE, MAX_MOTION_TEXT_SIZE);
    text_size_all_slider.set_increments(0.01, 0.1);
    text_size_all_slider.set_value(DEFAULT_MOTION_TEXT_SIZE);
    text_size_all_slider
        .widget()
        .set_tooltip_text(Some(&t("Text size for all texts")));
    text_content_section.append(&text_size_all_slider.widget());
    text_editor_box.append(&text_content_section);

    // Position sits directly under the content: anchor squares first, then
    // the alignment tray, direction icons and width row appended below as
    // their controls are built. The alignment and width controls are the
    // real Typography controls kept wired; the anchor and direction
    // toggles are visual until their model lands.
    let text_alignment_buttons: Vec<(MotionTextAlignment, ToggleButton)> = MotionTextAlignment::ALL
        .iter()
        .map(|&alignment| {
            let button = text_icon_toggle_button(alignment.label());
            let icon = text_alignment_icon(alignment);
            button.connect_toggled({
                let icon = icon.clone();
                move |_| icon.queue_draw()
            });
            button.set_child(Some(&icon));
            (alignment, button)
        })
        .collect();
    if let Some((_, first)) = text_alignment_buttons.first() {
        for (index, (_, button)) in text_alignment_buttons.iter().enumerate() {
            if index > 0 {
                button.set_group(Some(first));
            }
        }
    }
    let text_alignment_row = GtkBox::new(Orientation::Horizontal, 6);
    text_alignment_row.add_css_class("editor-text-align-row");
    text_alignment_row.set_hexpand(true);
    text_alignment_row.set_homogeneous(true);
    for (_, button) in &text_alignment_buttons {
        text_alignment_row.append(button);
    }

    let text_position_section = GtkBox::new(Orientation::Vertical, 8);
    text_position_section.add_css_class("editor-motion-settings-section");
    let position_header = GtkBox::new(Orientation::Horizontal, 6);
    let position_title = Label::new(Some(&t("Position")));
    position_title.add_css_class("editor-background-section-title");
    position_title.set_xalign(0.0);
    position_title.set_hexpand(true);
    position_header.append(&position_title);
    text_position_section.append(&position_header);

    let anchor_row = GtkBox::new(Orientation::Horizontal, 6);
    anchor_row.set_hexpand(true);
    anchor_row.set_homogeneous(true);
    // Side anchors (Left/Right) show both trays below; Top/Bottom show only
    // the alignment tray, so the direction row follows the anchor.
    let direction_row = GtkBox::new(Orientation::Horizontal, 6);
    direction_row.add_css_class("editor-text-align-row");
    direction_row.set_hexpand(true);
    direction_row.set_homogeneous(true);
    let mut text_anchor_buttons = Vec::new();
    let mut anchor_first: Option<ToggleButton> = None;
    for anchor in TextPositionAnchor::ALL {
        let cell = GtkBox::new(Orientation::Vertical, 4);
        cell.set_hexpand(true);
        let button = text_icon_toggle_button(anchor.label());
        button.add_css_class("editor-position-anchor-btn");
        let icon = text_position_anchor_icon(anchor);
        button.connect_toggled({
            let icon = icon.clone();
            move |_| icon.queue_draw()
        });
        button.connect_toggled({
            let direction_row = direction_row.clone();
            move |button| {
                if button.is_active() {
                    direction_row.set_visible(matches!(
                        anchor,
                        TextPositionAnchor::Left | TextPositionAnchor::Right
                    ));
                }
            }
        });
        button.set_child(Some(&icon));
        if let Some(first) = &anchor_first {
            button.set_group(Some(first));
        } else {
            anchor_first = Some(button.clone());
            button.set_active(true);
        }
        let caption = Label::new(Some(&t(anchor.label())));
        caption.add_css_class("editor-position-anchor-label");
        caption.set_halign(Align::Center);
        caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        text_anchor_buttons.push(button.clone());
        cell.append(&button);
        cell.append(&caption);
        anchor_row.append(&cell);
    }
    text_position_section.append(&anchor_row);
    text_position_section.append(&text_alignment_row);

    let text_tools_card = GtkBox::new(Orientation::Vertical, 8);
    text_tools_card.add_css_class("editor-text-tools-card");
    let text_word_styler = MotionWordStyler::new();
    text_tools_card.append(&text_word_styler.widget());
    let text_font_picker = MotionFontPicker::new();
    text_tools_card.append(&text_font_picker.widget());

    let text_size_slider = FillSlider::new_with_value_text(&t("Font Size"), |value, _, _| {
        format!("{:.1}", value * 10.0)
    });
    text_size_slider.set_range(MIN_MOTION_TEXT_SIZE, MAX_MOTION_TEXT_SIZE);
    text_size_slider.set_increments(0.01, 0.1);
    text_size_slider.set_value(DEFAULT_MOTION_TEXT_SIZE);
    text_tools_card.append(&text_size_slider.widget());
    let text_size_value = Label::new(None);
    text_size_value.set_visible(false);

    let text_font_style_row = GtkBox::new(Orientation::Horizontal, 6);
    text_font_style_row.add_css_class("editor-text-tools-row");
    text_font_style_row.set_hexpand(true);
    text_font_style_row.set_homogeneous(true);
    let text_bold_btn = text_glyph_toggle_button("B", "Bold", "editor-text-tools-bold");
    let text_italic_btn = text_icon_toggle_button("Italic");
    text_italic_btn.add_css_class("editor-text-tools-btn");
    text_italic_btn.add_css_class("editor-text-tools-italic");
    text_italic_btn.set_child(Some(&text_italic_icon()));
    let text_shadow_btn = text_icon_toggle_button("Shadow");
    text_shadow_btn.add_css_class("editor-text-tools-btn");
    text_shadow_btn.add_css_class("editor-text-tools-shadow");
    let shadow_icon = text_shadow_icon();
    text_shadow_btn.connect_toggled({
        let shadow_icon = shadow_icon.clone();
        move |_| shadow_icon.queue_draw()
    });
    text_shadow_btn.set_child(Some(&shadow_icon));
    text_font_style_row.append(&text_bold_btn);
    text_font_style_row.append(&text_italic_btn);
    text_font_style_row.append(&text_shadow_btn);
    text_tools_card.append(&text_font_style_row);

    let weight_heading = Label::new(Some(&t("Weight")));
    weight_heading.add_css_class("editor-background-section-title");
    weight_heading.set_xalign(0.0);
    text_tools_card.append(&weight_heading);
    let text_weight_row = GtkBox::new(Orientation::Horizontal, 6);
    text_weight_row.add_css_class("editor-text-weight-row");
    text_weight_row.set_hexpand(true);
    text_weight_row.set_homogeneous(true);
    let mut text_weight_buttons = Vec::new();
    let mut weight_first: Option<ToggleButton> = None;
    for (weight, name, class) in [
        (300u16, "Light", "editor-text-weight-light"),
        (400, "Regular", "editor-text-weight-regular"),
        (500, "Medium", "editor-text-weight-medium"),
    ] {
        let button = ToggleButton::new();
        button.add_css_class("editor-text-weight-btn");
        button.add_css_class(class);
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.set_tooltip_text(Some(&t(name)));
        button.update_property(&[gtk4::accessible::Property::Label(&t(name))]);
        let content = GtkBox::new(Orientation::Vertical, 2);
        content.set_valign(Align::Center);
        content.set_halign(Align::Center);
        let glyph = Label::new(Some("Aa"));
        glyph.add_css_class("editor-text-weight-glyph");
        glyph.set_halign(Align::Center);
        let caption = Label::new(Some(&t(name)));
        caption.add_css_class("editor-text-weight-caption");
        caption.set_halign(Align::Center);
        content.append(&glyph);
        content.append(&caption);
        button.set_child(Some(&content));
        if let Some(first) = &weight_first {
            button.set_group(Some(first));
        } else {
            weight_first = Some(button.clone());
        }
        if weight == 400 {
            button.set_active(true);
        }
        text_weight_row.append(&button);
        text_weight_buttons.push((weight, button));
    }
    text_tools_card.append(&text_weight_row);

    let text_line_spacing_slider =
        FillSlider::new_with_value_text(&t("Line height"), |value, _, _| format!("{value:.2}x"));
    text_line_spacing_slider.set_range(MIN_MOTION_TEXT_LINE_SPACING, MAX_MOTION_TEXT_LINE_SPACING);
    text_line_spacing_slider.set_increments(0.01, 0.1);
    text_line_spacing_slider.set_value(DEFAULT_MOTION_TEXT_LINE_SPACING);
    text_tools_card.append(&text_line_spacing_slider.widget());

    let text_letter_spacing_slider =
        FillSlider::new_with_value_text(&t("Letter spacing"), |value, _, _| {
            format!("{value:.2}em")
        });
    text_letter_spacing_slider.set_range(
        MIN_MOTION_TEXT_LETTER_SPACING,
        MAX_MOTION_TEXT_LETTER_SPACING,
    );
    text_letter_spacing_slider.set_increments(0.01, 0.05);
    text_letter_spacing_slider.set_value(DEFAULT_MOTION_TEXT_LETTER_SPACING);
    text_tools_card.append(&text_letter_spacing_slider.widget());

    let text_opacity_slider =
        FillSlider::new_with_value_text(&t("Opacity"), |value, _, _| format!("{value:.0}%"));
    text_opacity_slider.set_range(0.0, 100.0);
    text_opacity_slider.set_increments(1.0, 10.0);
    text_opacity_slider.set_value(100.0);
    let text_rotation_slider =
        FillSlider::new_with_value_text(&t("Rotation"), |value, _, _| format!("{value:.0}°"));
    text_rotation_slider.set_range(MIN_MOTION_TEXT_ROTATION, MAX_MOTION_TEXT_ROTATION);
    text_rotation_slider.set_increments(1.0, 15.0);
    text_rotation_slider.set_value(0.0);
    let text_outline_slider =
        FillSlider::new_with_value_text(&t("Outline"), |value, _, _| format!("{value:.2}em"));
    text_outline_slider.set_range(0.0, MAX_MOTION_TEXT_OUTLINE);
    text_outline_slider.set_increments(0.005, 0.05);
    text_outline_slider.set_value(0.0);
    let text_hidden_sliders = GtkBox::new(Orientation::Vertical, 8);
    text_hidden_sliders.set_visible(false);
    text_hidden_sliders.append(&text_opacity_slider.widget());
    text_hidden_sliders.append(&text_rotation_slider.widget());
    text_hidden_sliders.append(&text_outline_slider.widget());
    text_tools_card.append(&text_hidden_sliders);

    let text_divider = gtk4::Separator::new(Orientation::Horizontal);
    text_divider.add_css_class("editor-text-tools-divider");
    text_tools_card.append(&text_divider);
    let colors_heading = Label::new(Some(&t("Colors")));
    colors_heading.add_css_class("editor-background-section-title");
    colors_heading.set_xalign(0.0);
    text_tools_card.append(&colors_heading);

    let text_palette = gtk4::Grid::new();
    text_palette.add_css_class("editor-color-palette");
    text_palette.add_css_class("editor-text-palette");
    let tile_spacing = ui_px(6.0) as u32;
    text_palette.set_column_spacing(tile_spacing);
    text_palette.set_row_spacing(tile_spacing);
    text_palette.set_column_homogeneous(true);
    text_palette.set_row_homogeneous(true);
    text_palette.set_halign(Align::Fill);
    text_palette.set_hexpand(true);
    let text_color_picker = MotionTextColorPicker::new(window, &preview);
    text_palette.attach(&text_color_picker.widget(), 0, 0, 1, 1);
    let mut text_color_swatches = Vec::new();
    for (index, (name, rgb)) in super::super::color_control::PALETTE
        .iter()
        .take(19)
        .enumerate()
    {
        let color = super::super::color_control::palette_color(*rgb);
        let (red, green, blue, _) = crate::capture::editor::color::draw_color_to_rgba_u8(color);
        let value = [
            f64::from(red) / 255.0,
            f64::from(green) / 255.0,
            f64::from(blue) / 255.0,
        ];
        let swatch = text_color_swatch_button(value, name);
        let slot = index + 1;
        text_palette.attach(&swatch, (slot % 4) as i32, (slot / 4) as i32, 1, 1);
        text_color_swatches.push((value, swatch));
    }
    text_tools_card.append(&text_palette);

    let mut text_direction_buttons = Vec::new();
    let mut direction_first: Option<ToggleButton> = None;
    for glyph in TextDirectionGlyph::ALL {
        let button = text_icon_toggle_button(glyph.label());
        let icon = text_direction_icon(glyph);
        button.connect_toggled({
            let icon = icon.clone();
            move |_| icon.queue_draw()
        });
        button.set_child(Some(&icon));
        if let Some(first) = &direction_first {
            button.set_group(Some(first));
        } else {
            direction_first = Some(button.clone());
        }
        if glyph == TextDirectionGlyph::Horizontal {
            button.set_active(true);
        }
        text_direction_buttons.push(button.clone());
        direction_row.append(&button);
    }
    text_position_section.append(&direction_row);

    let text_width_slider = FillSlider::new_with_value_text(&t("Width"), {
        let auto = t("Auto");
        move |value, _, _| {
            if value <= 0.0 {
                auto.clone()
            } else {
                format!("{:.0}%", value.max(MIN_MOTION_TEXT_WIDTH) * 100.0)
            }
        }
    });
    text_width_slider.set_range(0.0, 0.6);
    text_width_slider.set_increments(0.01, 0.1);
    text_width_slider.set_value(DEFAULT_MOTION_TEXT_CANVAS_WIDTH);
    text_width_slider.widget().set_tooltip_text(Some(&t(
        "Paragraph width; Auto keeps the natural line width",
    )));
    let text_width_row = GtkBox::new(Orientation::Horizontal, 6);
    text_width_row.add_css_class("editor-text-width-row");
    text_width_row.set_hexpand(true);
    text_width_row.append(&text_width_slider.widget());
    let text_width_auto_btn = Button::with_label(&t("Auto"));
    text_width_auto_btn.add_css_class("editor-position-auto-btn");
    text_width_auto_btn.set_has_frame(false);
    text_width_auto_btn.set_valign(Align::Center);
    text_width_auto_btn.set_tooltip_text(Some(&t(
        "Paragraph width; Auto keeps the natural line width",
    )));
    text_width_auto_btn.connect_clicked({
        let text_width_slider = text_width_slider.clone();
        move |_| text_width_slider.set_value(0.0)
    });
    text_width_row.append(&text_width_auto_btn);
    text_position_section.append(&text_width_row);
    for (index, button) in text_anchor_buttons.iter().enumerate() {
        let width_row = text_width_row.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                width_row.set_visible(index == 0 || index == 2);
            }
        });
    }

    // Gap between the text and the mockup, following the selected anchor.
    let text_gap_slider =
        FillSlider::new_with_value_text(&t("Gap"), |value, _, _| format!("{value:.0}%"));
    text_gap_slider.set_range(0.0, 300.0);
    text_gap_slider.set_increments(1.0, 10.0);
    text_gap_slider.set_value(150.0);
    text_gap_slider
        .widget()
        .set_tooltip_text(Some(&t("Space between the text and the image")));
    text_position_section.append(&text_gap_slider.widget());
    text_editor_box.append(&text_position_section);

    // The attach buttons, pad and readout stay built and wired for the
    // preview drag; the panel positions text through the anchor and width
    // controls instead of a Placement section.
    let text_attach_buttons: Vec<(MotionTextCoordinateSpace, ToggleButton)> = [
        (MotionTextCoordinateSpace::Canvas, t("Canvas")),
        (MotionTextCoordinateSpace::image(), t("Image")),
    ]
    .iter()
    .map(|(space, label)| (*space, toggle_row_button(label)))
    .collect();
    let _text_attach_row = toggle_row(&text_attach_buttons);
    let text_pos_pad = MotionTextPad::new();
    let text_pos_readout = Label::new(Some(&motion_text_pos_readout(
        DEFAULT_MOTION_TEXT_POS_X,
        DEFAULT_MOTION_TEXT_POS_Y,
    )));
    text_pos_readout.add_css_class("recording-editor-zoom-kicker");
    text_pos_readout.set_xalign(0.0);
    let text_animation_section = GtkBox::new(Orientation::Vertical, 8);
    text_animation_section.set_margin_end(ui_px(16.0));
    let text_phase = Rc::new(Cell::new(0u8));
    let gallery = super::super::font_previews::Gallery::new(text_phase.clone());
    gallery.styles.append(&text_tools_card);
    let text_anim_buttons = gallery.effects.clone();
    let phase_row = GtkBox::new(Orientation::Horizontal, 0);
    phase_row.set_homogeneous(true);
    phase_row.add_css_class("editor-border-corner-row");
    let mut phase_buttons = Vec::new();
    let mut phase_first: Option<ToggleButton> = None;
    let phases: [(&str, fn(&gtk4::cairo::Context)); 3] = [
        ("Enter", draw_text_enter_icon),
        ("Emphasis", draw_text_emphasis_icon),
        ("Exit", draw_text_exit_icon),
    ];
    for (index, (name, draw_icon)) in phases.into_iter().enumerate() {
        let name = t(name);
        let icon = DrawingArea::new();
        icon.set_content_width(ui_px(18.0));
        icon.set_content_height(ui_px(18.0));
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        icon.set_can_target(false);
        icon.set_draw_func({
            let runtime = session.runtime.clone();
            move |widget, cr, width, height| {
                let color = widget.color();
                let effect = runtime.try_borrow().ok().and_then(|runtime| {
                    runtime
                        .motion
                        .selected_text_segment()
                        .or_else(|| runtime.motion.text_segments.first())
                        .map(|segment| {
                            let effect = segment.phase_effect(index as u8);
                            if index == 2 && segment.format.mirror_enter_exit {
                                effect.exit_counterpart()
                            } else {
                                effect
                            }
                        })
                });
                if let Some(effect) = effect.filter(|effect| {
                    *effect != crate::recording::editor::model::MotionTextAnimation::None
                }) {
                    super::super::font_previews::paint_text_effect_glyph(
                        cr,
                        effect,
                        f64::from(width) * 0.5,
                        f64::from(height) * 0.5,
                        f64::from(width.min(height)),
                        color,
                    );
                } else {
                    let _ = cr.save();
                    cr.set_source_rgba(
                        color.red().into(),
                        color.green().into(),
                        color.blue().into(),
                        color.alpha().into(),
                    );
                    cr.scale(f64::from(width) / 18.0, f64::from(height) / 18.0);
                    cr.set_line_width(ui_px_f(1.5));
                    cr.set_line_cap(gtk4::cairo::LineCap::Round);
                    cr.set_line_join(gtk4::cairo::LineJoin::Round);
                    draw_icon(cr);
                    let _ = cr.stroke();
                    let _ = cr.restore();
                }
            }
        });
        let content = GtkBox::new(Orientation::Vertical, 4);
        content.set_valign(Align::Center);
        content.append(&icon);
        content.append(&text_animation_caption(&name));
        let button = ToggleButton::new();
        button.set_has_frame(false);
        button.set_tooltip_text(Some(&name));
        button.update_property(&[gtk4::accessible::Property::Label(&name)]);
        button.set_child(Some(&content));
        button.add_css_class("editor-border-corner-option");
        button.connect_toggled({
            let icon = icon.clone();
            move |_| icon.queue_draw()
        });
        if let Some(first) = &phase_first {
            button.set_group(Some(first));
        } else {
            phase_first = Some(button.clone());
            button.set_active(true);
        }
        phase_row.append(&button);
        phase_buttons.push((index as u8, button));
    }
    text_animation_section.append(&phase_row);
    let mirror_row = GtkBox::new(Orientation::Horizontal, 8);
    mirror_row.add_css_class("editor-text-mirror-row");
    let mirror_label = Label::new(Some(&t("Mirror Enter & Exit")));
    mirror_label.set_hexpand(true);
    mirror_label.set_xalign(0.0);
    let text_mirror_switch = CheckButton::new();
    text_mirror_switch.add_css_class("recording-editor-toggle");
    text_mirror_switch.set_valign(Align::Center);
    text_mirror_switch
        .update_property(&[gtk4::accessible::Property::Label(&t("Mirror Enter & Exit"))]);
    mirror_row.append(&mirror_label);
    mirror_row.append(&text_mirror_switch);
    text_animation_section.append(&mirror_row);
    let timing_section = GtkBox::new(Orientation::Vertical, 8);
    timing_section.add_css_class("editor-text-animation-group");
    let timing_label = Label::new(Some(&t("Timing")));
    timing_label.add_css_class("editor-text-animation-heading");
    timing_label.set_xalign(0.0);
    timing_section.append(&timing_label);
    text_animation_section.append(&timing_section);
    let text_scope_box = GtkBox::new(Orientation::Vertical, 8);
    text_scope_box.add_css_class("editor-text-animation-group");
    text_scope_box.set_tooltip_text(Some(&t("Choose which parts of the text animate together")));
    let text_scope_label = Label::new(Some(&t("Animate By")));
    text_scope_label.add_css_class("editor-text-animation-heading");
    text_scope_label.set_xalign(0.0);
    text_scope_box.append(&text_scope_label);
    let text_scope_row = Grid::new();
    text_scope_row.set_column_homogeneous(true);
    text_scope_row.set_column_spacing(8);
    text_scope_row.set_row_spacing(8);
    text_scope_row.set_hexpand(true);

    let text_scope_buttons: Vec<(MotionTextScope, ToggleButton)> = MotionTextScope::ALL
        .iter()
        .enumerate()
        .map(|(index, &scope)| {
            let name = t(scope.label());
            let button = ToggleButton::new();
            button.add_css_class("editor-text-scope-button");
            button.set_has_frame(false);
            button.set_hexpand(true);
            button.set_tooltip_text(Some(&name));
            button.update_property(&[gtk4::accessible::Property::Label(&name)]);
            let content = GtkBox::new(Orientation::Vertical, 4);
            content.set_valign(Align::Start);
            let caption = text_animation_caption(&name);
            caption.set_xalign(0.0);
            content.append(&caption);
            let (revealed, waiting, lines) = match scope {
                MotionTextScope::Character => ("A", "BCD", 1),
                MotionTextScope::Word => ("The", " quick fox", 1),
                MotionTextScope::Line => ("The quick fox", "\njumps over", 2),
                MotionTextScope::Block => ("The quick fox\njumps over", "", 2),
            };
            let sample = Label::new(None);
            sample.set_markup(&format!(
                "<b>{revealed}</b><span alpha=\"55%\">{waiting}</span>"
            ));
            sample.add_css_class("editor-text-scope-sample");
            sample.set_xalign(0.0);
            if scope == MotionTextScope::Character {
                sample.add_css_class("editor-text-scope-letters");
            }
            sample.set_wrap(lines > 1);
            sample.set_lines(lines);
            sample.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            content.append(&sample);
            button.set_child(Some(&content));
            text_scope_row.attach(&button, (index % 2) as i32, (index / 2) as i32, 1, 1);
            (scope, button)
        })
        .collect();
    if let Some((_, first)) = text_scope_buttons.first() {
        for (index, (_, button)) in text_scope_buttons.iter().enumerate() {
            if index > 0 {
                button.set_group(Some(first));
            }
        }
    }
    text_scope_box.append(&text_scope_row);

    let text_transition_slider = FillSlider::new_with_value_text(&t("Duration"), |value, _, _| {
        format!("{}s", (value / 10.0).round() / 100.0)
    });
    text_transition_slider.set_range(
        MIN_MOTION_TEXT_TRANSITION_SECONDS * 1000.0,
        MAX_MOTION_TEXT_TRANSITION_SECONDS * 1000.0,
    );
    text_transition_slider.set_increments(10.0, 50.0);
    text_transition_slider.set_value(DEFAULT_MOTION_TEXT_TRANSITION_SECONDS * 1000.0);
    text_transition_slider
        .widget()
        .set_tooltip_text(Some(&t("Duration of the selected animation")));

    timing_section.append(&text_transition_slider.widget());

    let text_typewriter_box = GtkBox::new(Orientation::Vertical, 0);
    let text_typewriter_slider = FillSlider::new_with_value_text(&t("Duration"), |value, _, _| {
        format!("{:.2}s", value / 1000.0)
    });
    text_typewriter_slider.set_range(
        MIN_MOTION_TEXT_TRANSITION_SECONDS * 1000.0,
        MAX_MOTION_TEXT_TRANSITION_SECONDS * 1000.0,
    );
    text_typewriter_slider.set_increments(10.0, 50.0);
    text_typewriter_slider.set_value(DEFAULT_MOTION_TEXT_TYPEWRITER_SECONDS * 1000.0);
    text_typewriter_slider
        .widget()
        .set_tooltip_text(Some(&t("Time to reveal all text")));
    text_typewriter_box.append(&text_typewriter_slider.widget());
    text_typewriter_box.set_visible(false);

    text_animation_section.append(&text_scope_box);

    let text_pages = gtk4::Stack::new();
    text_pages.set_vhomogeneous(false);
    text_pages.set_vexpand(true);
    text_pages.set_transition_type(gtk4::StackTransitionType::Crossfade);
    for (name, content) in [
        ("style", &text_editor_box),
        ("animate", &text_animation_section),
    ] {
        let scroll = ScrolledWindow::new();
        scroll.set_policy(PolicyType::Never, PolicyType::External);
        scroll.add_css_class("editor-inspector-scroll");
        scroll.set_vexpand(true);
        scroll.set_propagate_natural_height(false);
        scroll.set_child(Some(content));
        text_pages.add_named(&scroll, Some(name));
    }
    let text_tabs = panel_text_tabs();
    text_tabs.set_margin_end(ui_px(16.0));
    let style_tab = panel_text_tab("Style", "Style");
    let animate_tab = panel_text_tab("Animate", "Animate");
    animate_tab.set_group(Some(&style_tab));
    for (name, button) in [("style", &style_tab), ("animate", &animate_tab)] {
        let pages = text_pages.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                pages.set_visible_child_name(name);
            }
        });
        text_tabs.append(button);
    }
    style_tab.set_active(true);
    let text_controls = GtkBox::new(Orientation::Vertical, 0);
    text_controls.set_vexpand(true);
    text_controls.append(&text_tabs);
    text_controls.append(&text_pages);
    text_box.append(&text_controls);
    text_editor_box.set_visible(false);
    text_editor_box
        .bind_property("visible", &text_controls, "visible")
        .sync_create()
        .build();

    let appearance_inspector = build_motion_appearance_panel(window, &session, &preview, None);

    let confirm_overlay = GtkBox::new(Orientation::Vertical, 0);
    confirm_overlay.add_css_class("editor-motion-confirm-scrim");
    confirm_overlay.set_halign(Align::Fill);
    confirm_overlay.set_valign(Align::Fill);
    confirm_overlay.set_hexpand(true);
    confirm_overlay.set_vexpand(true);
    confirm_overlay.set_visible(false);
    confirm_overlay.set_can_target(true);

    // The Motion preview is Studio content, so it carries the preview mark
    // while the licence is locked. The cached licence read keeps painting
    // off the entitlement file, and the timer redraws the preview when the
    // mark appears or goes away so it never needs an editor restart.
    let studio_mark = StudioMark::new();
    {
        let runtime = session.runtime.clone();
        let studio_mark = studio_mark.clone();
        super::super::studio_mark::install_redraw_when(&preview, move || {
            studio_mark.locked()
                && runtime
                    .try_borrow()
                    .map(|runtime| runtime.card.is_some())
                    .unwrap_or(false)
        });
    }
    let text_drag = Rc::new(Cell::new(None::<super::super::motion_render::TextDrag>));
    let drag_preview_cache = Rc::new(RefCell::new(None::<super::preview::TextlessPreviewFrame>));
    let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
    let hover = gtk4::EventControllerMotion::new();
    hover.connect_motion({
        let drag = text_drag.clone();
        let runtime = session.runtime.clone();
        let pointer = pointer.clone();
        let preview = preview.downgrade();
        move |_, x, y| {
            pointer.set(Some((x, y)));
            if drag.get().is_some() || runtime.borrow().motion.text_segments.is_empty() {
                return;
            }
            if let Some(preview) = preview.upgrade() {
                preview.queue_draw();
            }
        }
    });
    hover.connect_leave({
        let pointer = pointer.clone();
        let preview = preview.downgrade();
        move |_| {
            pointer.set(None);
            if let Some(preview) = preview.upgrade() {
                preview.queue_draw();
            }
        }
    });
    preview.add_controller(hover);
    preview.set_draw_func({
        let drag = text_drag.clone();
        let drag_preview_cache = drag_preview_cache.clone();
        let session_runtime = session.runtime.clone();
        let studio_mark = studio_mark.clone();
        let prefers_dark = session.prefers_dark;
        move |widget, context, width, height| {
            // The cached surface contains pixels, while GTK allocates in
            // logical units. Keep the scene inset fixed at both resolutions.
            let density = if width > 96 && height > 96 {
                widget.scale_factor().clamp(1, 2)
            } else {
                1
            };
            let scale = f64::from(density);
            let inset = super::super::motion_render::PREVIEW_INSET;
            let pad = inset * (density - 1);
            let width = width * density - 2 * pad;
            let height = height * density - 2 * pad;
            let _ = context.save();
            context.scale(1.0 / scale, 1.0 / scale);
            context.translate(pad.into(), pad.into());
            if let Some(current) = drag.get() {
                super::preview::draw_motion_preview_dragging(
                    context,
                    width,
                    height,
                    scale,
                    &session_runtime,
                    prefers_dark,
                    &studio_mark,
                    &drag_preview_cache,
                    current.card_offset,
                );
            } else {
                drag_preview_cache.borrow_mut().take();
                super::draw_motion_preview(
                    context,
                    width,
                    height,
                    scale,
                    &session_runtime,
                    prefers_dark,
                    &studio_mark,
                );
            }
            let _ = context.restore();
            let point = pointer.get().or_else(|| drag.get().map(|d| d.point));
            let Ok(runtime) = session_runtime.try_borrow() else {
                return;
            };
            if runtime.motion.text_segments.is_empty()
                || (point.is_none() && runtime.inline_text_edit.is_none())
            {
                return;
            }
            let Some(card) = runtime.card.as_ref() else {
                return;
            };
            let time = super::preview::preview_time(&runtime);
            let motion = super::preview::preview_motion(&runtime);
            let layout = super::super::motion_render::motion_preview_card_layout(
                card,
                f64::from(width + 2 * pad) / scale,
                f64::from(height + 2 * pad) / scale,
                &motion,
                time,
            );
            if let Some(drag) = drag.get() {
                drag.draw(context, layout, &motion, time);
            } else if let Some(edit) = runtime.inline_text_edit {
                if let Some(bounds) = super::super::motion_render::text_bounds_at(
                    context, layout, &motion, time, edit.index,
                ) {
                    super::super::motion_render::draw_text_hover(context, bounds);
                    super::super::motion_render::draw_text_drag_bar(context, bounds);
                }
                if runtime.inline_text_caret_visible {
                    if let Some(line) = super::super::motion_render::text_caret_line(
                        context,
                        layout,
                        &motion,
                        time,
                        edit.index,
                        edit.cursor,
                    ) {
                        super::super::motion_render::draw_text_caret(context, line);
                    }
                }
            } else if let Some(point) = point {
                if let Some((_, bounds)) =
                    super::super::motion_render::hovered_text(context, layout, &motion, time, point)
                {
                    super::super::motion_render::draw_text_hover(context, bounds);
                    super::super::motion_render::draw_text_drag_bar(context, bounds);
                } else if let Some(bounds) = super::super::motion_render::active_text_bounds(
                    context,
                    layout,
                    &motion,
                    time,
                    runtime.motion.selected_text,
                ) {
                    super::super::motion_render::draw_text_drag_bar(context, bounds);
                }
            }
        }
    });

    (
        MotionModeParts {
            shell: MotionModeShellParts {
                static_toolbar,
                static_btn,
                motion_btn,
                frame_btn,
                preview,
                page,
                confirm_overlay,
            },
            timeline: MotionTimelineParts {
                play_btn: timeline.play_btn,
                skip_back: timeline.skip_back,
                skip_forward: timeline.skip_forward,
                undo_btn,
                redo_btn,
                playhead_clock: timeline.playhead_clock,
                duration_clock: timeline.duration_clock,
                timeline_card: timeline.dock,
                ruler: timeline.ruler,
                source_track: timeline.source_track,
                motion_track: timeline.track,
                text_track: timeline.text_track,
                playhead_overlay: timeline.playhead,
                hover_playhead: timeline.hover_playhead,
                playhead_hovered: timeline.playhead_hovered,
            },
            panels: MotionPanelParts {
                inspector,
                appearance_inspector,
                text_inspector: text_box.clone(),
            },
            shared: MotionSharedControlParts {
                duration_slider,
                duration_value,
                blur_slider,
                blur_value,
                blur_shutter_slider,
                blur_shutter_value,
                clip_hint,
                inspector_syncing,
            },
            text: MotionTextControlParts {
                gallery,
                pages: text_pages,
                text_drag,
                phase_buttons,
                text_phase,
                text_mirror_row: mirror_row,
                text_mirror_switch,
                text_title,
                text_empty_box,
                text_editor_box,
                text_add_btn,
                text_views,
                text_new_btn,
                text_pos_pad,
                text_pos_readout,
                text_attach_buttons,
                text_word_styler,
                text_font_picker,
                text_bold_btn,
                text_italic_btn,
                text_color_picker,
                text_opacity_slider,
                text_alignment_buttons,
                text_width_slider,
                text_width_auto_btn,
                text_gap_slider,
                text_anchor_buttons,
                text_direction_buttons,
                text_size_slider,
                text_size_all_slider,
                text_weight_buttons,
                text_size_value,
                text_color_swatches,
                text_line_spacing_slider,
                text_letter_spacing_slider,
                text_rotation_slider,
                text_outline_slider,
                text_shadow_btn,
                text_anim_buttons,
                text_scope_box,
                text_scope_buttons,
                text_transition_slider,
                text_typewriter_box,
                text_typewriter_slider,
            },
            transform: MotionTransformControlParts {
                camera_panel: GtkBox::new(Orientation::Vertical, 8),
                clip_box,
                hierarchy,
                motion_add_btn,
                scale_slider,
                intensity_slider,
                intensity_value,
                anchor_pad,
                yaw_slider,
                yaw_value,
                pitch_slider,
                pitch_value,
                roll_slider,
                roll_value,
                perspective_slider,
                perspective_value,
                position_pad,
                pos_x_slider,
                pos_x_value,
                pos_y_slider,
                pos_y_value,
                ease_slider,
                ease_value,
                timing_kind_buttons,
                fit_duration,
            },
        },
        session,
    )
}

fn timing_mode_button(label: &str, timing: MotionEffectTransformTiming) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("editor-border-corner-option");
    button.set_has_frame(false);
    button.set_tooltip_text(Some(label));
    let content = GtkBox::new(Orientation::Vertical, 3);
    content.append(&timing_curve_icon(timing, 30, 20));
    let caption = text_animation_caption(label);
    caption.set_ellipsize(pango::EllipsizeMode::End);
    content.append(&caption);
    button.set_child(Some(&content));
    button
}

pub(in crate::capture::editor::window) fn motion_settings_section(title: &str) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, 8);
    section.add_css_class("editor-motion-settings-section");
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("editor-background-section-title");
    heading.set_xalign(0.0);
    section.append(&heading);
    section
}

/// One member of a segmented Motion toggle row.
fn toggle_row_button(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(label);
    button.add_css_class("recording-editor-zoom-easing-btn");
    button.set_has_frame(false);
    button.set_hexpand(true);
    if let Some(label) = button.child().and_downcast::<Label>() {
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    button
}

/// Group segmented toggles into one row so exactly one stays active.
fn toggle_row<T: Copy>(buttons: &[(T, ToggleButton)]) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.add_css_class("recording-editor-zoom-easing");
    row.set_hexpand(true);
    row.set_homogeneous(true);
    if let Some((_, first)) = buttons.first() {
        for (index, (_, button)) in buttons.iter().enumerate() {
            if index > 0 {
                button.set_group(Some(first));
            }
        }
    }
    for (_, button) in buttons {
        row.append(button);
    }
    row
}

/// Installed font families for the title's font selector, straight from the
/// same Pango font map that shapes the text.
/// One quiet icon toggle for the Typography section: no label pill, just the
/// glyph, with the full name in the tooltip.
fn text_glyph_toggle_button(glyph: &str, tooltip: &str, class: &str) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("editor-text-tools-btn");
    button.add_css_class(class);
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(&t(tooltip)));
    button.update_property(&[gtk4::accessible::Property::Label(&t(tooltip))]);
    let label = Label::new(Some(glyph));
    label.set_valign(Align::Center);
    button.set_child(Some(&label));
    button
}

fn text_color_swatch_button(rgb: [f64; 3], name: &str) -> Button {
    let button = Button::new();
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.add_css_class("editor-text-color-swatch");
    button.set_tooltip_text(Some(&t(name)));
    button.update_property(&[gtk4::accessible::Property::Label(&t(name))]);
    let area = DrawingArea::new();
    area.set_can_target(false);
    area.set_draw_func(move |_, cr, width, height| {
        let stroke = ui_px_f(1.0);
        let inset = stroke * 0.5;
        let w = f64::from(width) - inset;
        let h = f64::from(height) - inset;
        let r = ui_px_f(8.0).min((w.min(h) - inset) * 0.5);
        if r <= 0.0 {
            return;
        }
        let turn = std::f64::consts::FRAC_PI_2;
        cr.arc(w - r, inset + r, r, -turn, 0.0);
        cr.arc(w - r, h - r, r, 0.0, turn);
        cr.arc(inset + r, h - r, r, turn, 2.0 * turn);
        cr.arc(inset + r, inset + r, r, 2.0 * turn, 3.0 * turn);
        cr.close_path();
        cr.set_source_rgb(rgb[0], rgb[1], rgb[2]);
        cr.fill_preserve().ok();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
        cr.set_line_width(stroke);
        cr.stroke().ok();
    });
    button.set_child(Some(&area));
    button
}

fn text_icon_toggle_button(tooltip: &str) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("editor-text-icon-btn");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(&t(tooltip)));
    button
}

fn text_animation_caption(label: &str) -> Label {
    let caption = Label::new(Some(label));
    caption.add_css_class("editor-text-animation-caption");
    caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    caption
}

fn draw_type_icon(cr: &gtk4::cairo::Context, center_x: f64) {
    cr.move_to(center_x - 4.5, 14.0);
    cr.line_to(center_x, 4.0);
    cr.line_to(center_x + 4.5, 14.0);
    cr.move_to(center_x - 2.9, 10.5);
    cr.line_to(center_x + 2.9, 10.5);
}

fn draw_text_enter_icon(cr: &gtk4::cairo::Context) {
    draw_type_icon(cr, 7.0);
    cr.move_to(14.5, 2.5);
    cr.line_to(14.5, 15.5);
    cr.move_to(13.0, 2.5);
    cr.line_to(16.0, 2.5);
    cr.move_to(13.0, 15.5);
    cr.line_to(16.0, 15.5);
}

fn draw_text_emphasis_icon(cr: &gtk4::cairo::Context) {
    cr.move_to(1.0, 9.0);
    cr.line_to(5.0, 9.0);
    cr.line_to(7.5, 3.0);
    cr.line_to(10.5, 15.0);
    cr.line_to(13.0, 9.0);
    cr.line_to(17.0, 9.0);
}

fn draw_text_exit_icon(cr: &gtk4::cairo::Context) {
    cr.move_to(8.0, 3.0);
    cr.line_to(3.0, 3.0);
    cr.line_to(3.0, 15.0);
    cr.line_to(8.0, 15.0);
    cr.move_to(6.5, 9.0);
    cr.line_to(15.5, 9.0);
    cr.move_to(12.5, 5.5);
    cr.line_to(16.0, 9.0);
    cr.line_to(12.5, 12.5);
}

/// An italic glyph: slanted stem with top and bottom serifs.
fn text_italic_icon() -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(18.0));
    area.set_content_height(ui_px(18.0));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(|widget, cr, width, height| {
        let color = widget.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        let scale = f64::from(width.min(height)) / 18.0;
        cr.translate(f64::from(width) / 2.0, f64::from(height) / 2.0);
        cr.scale(scale, scale);
        cr.set_line_cap(gtk4::cairo::LineCap::Butt);
        cr.set_line_width(2.1);
        cr.move_to(1.5, -7.0);
        cr.line_to(-1.5, 7.0);
        cr.stroke().ok();
        cr.set_line_width(1.5);
        cr.move_to(-2.7, -7.0);
        cr.line_to(5.7, -7.0);
        cr.move_to(-5.7, 7.0);
        cr.line_to(2.7, 7.0);
        cr.stroke().ok();
    });
    area
}

/// The shadow toggle's glyph: a card outline with its soft drop behind it.
fn text_shadow_icon() -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(18.0));
    area.set_content_height(ui_px(18.0));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(|widget, cr, _width, _height| {
        let color = widget.color();
        cr.set_line_width(ui_px_f(1.5));
        icon_rounded_rect(cr, 6.5, 6.5, 8.5, 8.5, 2.0);
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()) * 0.38,
        );
        cr.fill().ok();
        icon_rounded_rect(cr, 3.0, 3.0, 9.0, 9.0, 2.0);
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.fill().ok();
    });
    area
}

/// An alignment glyph: three short lines grouped left, centre or right.
fn text_alignment_icon(alignment: MotionTextAlignment) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(20.0));
    area.set_content_height(ui_px(14.0));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, cr, _width, _height| {
        let color = widget.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        cr.set_line_width(ui_px_f(1.6));
        for (index, length) in [11.0_f64, 11.0, 7.0].iter().enumerate() {
            let y = 3.5 + f64::from(index as i32) * 3.5;
            let x0 = match alignment {
                MotionTextAlignment::Left => 3.0,
                MotionTextAlignment::Center => 10.0 - length / 2.0,
                MotionTextAlignment::Right => 17.0 - length,
            };
            cr.move_to(x0, y);
            cr.line_to(x0 + length, y);
        }
        cr.stroke().ok();
    });
    area
}

fn icon_rounded_rect(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    cr.new_sub_path();
    cr.move_to(x + radius, y);
    cr.line_to(x + width - radius, y);
    cr.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.line_to(x + width, y + height - radius);
    cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    cr.line_to(x + radius, y + height);
    cr.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    cr.line_to(x, y + radius);
    cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// One anchor square of the Position section: where the text block anchors
/// inside its box. Visual for now; the position model lands later.
#[derive(Clone, Copy, PartialEq)]
enum TextPositionAnchor {
    Left,
    Top,
    Right,
    Bottom,
}

impl TextPositionAnchor {
    const ALL: [Self; 4] = [Self::Left, Self::Top, Self::Right, Self::Bottom];

    fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Top => "Top",
            Self::Right => "Right",
            Self::Bottom => "Bottom",
        }
    }
}

/// An anchor square: a mini box with its "Aa" sitting at the anchored edge.
fn text_position_anchor_icon(anchor: TextPositionAnchor) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(36.0));
    area.set_content_height(ui_px(36.0));
    area.set_can_target(false);
    area.set_draw_func(move |widget, cr, width, height| {
        let color = widget.color();
        let (w, h) = (f64::from(width), f64::from(height));
        let (x, y, bw, bh) = match anchor {
            TextPositionAnchor::Left => (3.0, 3.0, w * 0.44, h - 6.0),
            TextPositionAnchor::Top => (3.0, 3.0, w - 6.0, h * 0.44),
            TextPositionAnchor::Right => (w * 0.56 - 3.0, 3.0, w * 0.44, h - 6.0),
            TextPositionAnchor::Bottom => (3.0, h * 0.56 - 3.0, w - 6.0, h * 0.44),
        };
        icon_rounded_rect(cr, x, y, bw, bh, 6.0);
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            0.14,
        );
        let _ = cr.fill();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.select_font_face(
            "Sans",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(ui_px_f(10.0));
        if let Ok(extents) = cr.text_extents("Aa") {
            cr.move_to(
                x + (bw - extents.width()) * 0.5 - extents.x_bearing(),
                y + (bh - extents.height()) * 0.5 - extents.y_bearing(),
            );
            let _ = cr.show_text("Aa");
        }
    });
    area
}

/// The direction icons under the alignment tray: vertical lines hugging the
/// start or end edge, or the horizontal centred lines between them. Visual
/// for now.
#[derive(Clone, Copy, PartialEq)]
enum TextDirectionGlyph {
    VerticalStart,
    Horizontal,
    VerticalEnd,
}

impl TextDirectionGlyph {
    const ALL: [Self; 3] = [Self::VerticalStart, Self::Horizontal, Self::VerticalEnd];

    fn label(self) -> &'static str {
        match self {
            Self::VerticalStart => "Start",
            Self::Horizontal => "Horizontal",
            Self::VerticalEnd => "End",
        }
    }
}

fn text_direction_icon(glyph: TextDirectionGlyph) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(20.0));
    area.set_content_height(ui_px(14.0));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, cr, _width, _height| {
        let color = widget.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        cr.set_line_width(ui_px_f(1.6));
        match glyph {
            TextDirectionGlyph::Horizontal => {
                for (index, length) in [11.0_f64, 11.0, 7.0].iter().enumerate() {
                    let y = 3.5 + f64::from(index as i32) * 3.5;
                    let x0 = 10.0 - length / 2.0;
                    cr.move_to(x0, y);
                    cr.line_to(x0 + length, y);
                }
            }
            TextDirectionGlyph::VerticalStart | TextDirectionGlyph::VerticalEnd => {
                let start = glyph == TextDirectionGlyph::VerticalStart;
                let edge = if start { 1.5 } else { 12.5 };
                cr.move_to(2.0, edge);
                cr.line_to(18.0, edge);
                for (x, length) in [(5.0, 6.0), (10.0, 8.0), (15.0, 4.0)] {
                    let y = if start { 4.5 } else { 9.5 };
                    cr.move_to(x, y);
                    cr.line_to(x, if start { y + length } else { y - length });
                }
            }
        }
        cr.stroke().ok();
    });
    area
}

/// Placement read-out for the text pad. The pad is the control; this is the
/// exact value it lands on, in the same percentages the X/Y sliders showed
/// before they were replaced.
pub(super) fn motion_text_pos_readout(pos_x: f64, pos_y: f64) -> String {
    format!("X {:.0}%  ·  Y {:.0}%", pos_x * 100.0, pos_y * 100.0)
}
