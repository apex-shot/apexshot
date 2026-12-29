use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::cairo::{Context, ImageSurface};
use gtk4::{
    glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, DrawingArea, Entry,
    EventControllerFocus, EventControllerScroll, EventControllerScrollFlags, FileChooserAction,
    FileChooserNative, FileFilter, GestureDrag, Image, Label, Orientation, ResponseType,
    ToggleButton,
};

use crate::capture::editor::window::icon_names;
use crate::i18n::t;
use crate::recording::editor::model::{MotionWatermark, WatermarkMode, WatermarkStyle};

use super::session::MotionSession;
use super::watermark_pad::MotionWatermarkPad;

const MODES: [(WatermarkMode, &str); 3] = [
    (WatermarkMode::Text, "Text"),
    (WatermarkMode::Image, "Image"),
    (WatermarkMode::ImageText, "Both"),
];
const STYLE_ORDER: [WatermarkStyle; 4] = [
    WatermarkStyle::Default,
    WatermarkStyle::Shadow,
    WatermarkStyle::Glass,
    WatermarkStyle::Badge,
];
const STYLE_LABELS: [&str; 4] = ["Plain", "Shadow", "Glass", "Badge"];

/// Watermark coordinates are normalized to the canvas so placement remains
/// stable between static and motion previews and exports.
///
/// Switching modes hides unused fields without discarding their contents.
pub(in crate::capture::editor::window) fn build_motion_watermark_panel(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
) -> GtkBox {
    let watermark = canvas_settings(&session.runtime.borrow().motion.watermark);
    let panel = GtkBox::new(Orientation::Vertical, 12);
    panel.add_css_class("editor-motion-tool-page");
    panel.add_css_class("editor-motion-watermark-section");
    panel.set_hexpand(false);
    panel.set_vexpand(false);

    let section = GtkBox::new(Orientation::Vertical, 10);
    section.add_css_class("editor-motion-settings-section");
    panel.append(&section);

    let body = GtkBox::new(Orientation::Vertical, 13);
    body.set_hexpand(true);
    section.append(&body);

    let initial_page = watermark.mode;
    let page = Rc::new(Cell::new(initial_page));
    let modes = GtkBox::new(Orientation::Horizontal, 0);
    modes.add_css_class("recording-editor-bg-tabs");
    modes.set_homogeneous(true);
    let mode_buttons = MODES.map(|(mode, label)| {
        let button = tone_button(label);
        modes.append(&button);
        (mode, button)
    });
    for (_, button) in &mode_buttons[1..] {
        button.set_group(Some(&mode_buttons[0].1));
    }
    body.append(&modes);

    // ── Image picker ──
    let selected_name = watermark
        .image_file_name
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .map(str::to_owned);
    let initial_surface = session.runtime.borrow().watermark_surface.is_some();

    let picker_row = GtkBox::new(Orientation::Horizontal, 6);
    picker_row.set_hexpand(true);
    let picker = Button::new();
    picker.add_css_class("editor-bg-mark-image");
    picker.set_has_frame(false);
    picker.update_property(&[gtk4::accessible::Property::Label(&t(
        "Choose Watermark Image",
    ))]);
    picker.set_tooltip_text(Some(
        selected_name
            .as_deref()
            .unwrap_or(&t("Choose Watermark Image")),
    ));
    picker.set_hexpand(true);
    let picker_inner = GtkBox::new(Orientation::Horizontal, ui_px(7.0));
    picker_inner.set_margin_start(ui_px(6.0));
    picker_inner.set_margin_end(ui_px(8.0));
    let thumbnail = DrawingArea::new();
    thumbnail.add_css_class("recording-editor-bg-custom-swatch");
    thumbnail.set_content_width(ui_px(28.0));
    thumbnail.set_content_height(ui_px(28.0));
    thumbnail.set_valign(Align::Center);
    thumbnail.set_can_target(false);
    thumbnail.set_visible(initial_surface);
    thumbnail.set_draw_func({
        let runtime = session.runtime.clone();
        move |_, cr, width, height| {
            let surface = runtime
                .try_borrow()
                .ok()
                .and_then(|runtime| runtime.watermark_surface.clone());
            if let Some(surface) = surface {
                paint_thumbnail_surface(cr, width, height, &surface);
            }
        }
    });
    let thumbnail_placeholder = Image::from_icon_name("image-x-generic-symbolic");
    thumbnail_placeholder.set_pixel_size(ui_px(15.0));
    thumbnail_placeholder.set_halign(Align::Center);
    thumbnail_placeholder.set_valign(Align::Center);
    thumbnail_placeholder.set_size_request(ui_px(28.0), ui_px(28.0));
    thumbnail_placeholder.set_can_target(false);
    thumbnail_placeholder.add_css_class("dim-label");
    thumbnail_placeholder.set_visible(!initial_surface);
    picker_inner.append(&thumbnail);
    picker_inner.append(&thumbnail_placeholder);
    let filename = Label::new(None);
    filename.set_xalign(0.0);
    filename.set_hexpand(true);
    filename.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    filename.set_max_width_chars(14);
    picker_inner.append(&filename);
    picker.set_child(Some(&picker_inner));
    picker_row.append(&picker);

    let clear = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    clear.add_css_class("editor-mark-delete");
    clear.set_valign(Align::Center);
    clear.set_tooltip_text(Some(&t("Remove the watermark image")));
    clear.set_sensitive(selected_name.is_some());
    clear.set_visible(selected_name.is_some());

    // ── Text entry ──
    let text_row = GtkBox::new(Orientation::Horizontal, 6);
    text_row.add_css_class("editor-motion-content-field");
    text_row.set_size_request(-1, ui_px(40.0));
    text_row.set_hexpand(true);
    text_row.set_valign(Align::Center);
    let text_glyph = text_glyph_icon();
    text_glyph.set_margin_start(ui_px(9.0));
    let text_entry = Entry::new();
    text_entry.set_has_frame(false);
    text_entry.set_hexpand(true);
    text_entry.set_valign(Align::Center);
    text_entry.set_placeholder_text(Some(&t("Watermark")));
    text_entry.set_width_chars(5);
    text_entry.set_max_width_chars(10);
    text_entry.set_text(&watermark.text);
    text_entry.set_tooltip_text(Some(&t("Watermark text")));
    text_row.append(&text_glyph);
    text_row.append(&text_entry);
    picker_row.append(&clear);
    let content = GtkBox::new(Orientation::Vertical, ui_px(6.0));
    content.append(&text_row);
    content.append(&picker_row);
    body.append(&content);

    let style_row = gtk4::Grid::new();
    style_row.set_column_homogeneous(true);
    style_row.set_column_spacing(ui_px(6.0) as u32);
    style_row.set_row_spacing(ui_px(6.0) as u32);
    let styles = std::array::from_fn::<_, 4, _>(|index| {
        let style = STYLE_ORDER[index];
        let button = style_choice(style, &t(STYLE_LABELS[index]), session.runtime.clone());
        style_row.attach(&button, (index % 2) as i32, (index / 2) as i32, 1, 1);
        (style, button)
    });
    for (_, button) in &styles[1..] {
        button.set_group(Some(&styles[0].1));
    }
    for (style, button) in &styles {
        button.set_active(*style == watermark.style);
    }
    // ── Light / Dark ──
    let tone_row = GtkBox::new(Orientation::Horizontal, 0);
    tone_row.add_css_class("recording-editor-bg-tabs");
    tone_row.set_homogeneous(true);
    let light_button = tone_button("Light");
    let dark_button = tone_button("Dark");
    dark_button.set_group(Some(&light_button));
    if watermark.dark {
        dark_button.set_active(true);
    } else {
        light_button.set_active(true);
    }
    tone_row.append(&light_button);
    tone_row.append(&dark_button);
    let appearance = GtkBox::new(Orientation::Horizontal, ui_px(8.0));
    appearance.add_css_class("editor-mark-appearance");
    let heading = Label::new(Some(&t("Tone")));
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    appearance.append(&heading);
    tone_row.set_hexpand(false);
    appearance.append(&tone_row);
    let details = GtkBox::new(Orientation::Vertical, ui_px(8.0));
    body.append(&details);

    // ── Position / Size / Inset ──
    let (pad, pad_widget) = MotionWatermarkPad::new(session.runtime.clone());
    pad_widget.set_hexpand(true);
    pad_widget.update_property(&[gtk4::accessible::Property::Label(&t("Watermark position"))]);
    details.append(&appearance);
    details.append(&pad_widget);
    let dimensions = GtkBox::new(Orientation::Horizontal, ui_px(8.0));
    dimensions.set_homogeneous(true);
    dimensions.add_css_class("editor-bg-mark-controls");

    let (size_cell, set_size_display) = compact_percent_cell(
        "Size",
        watermark.size * 100.0,
        2.0,
        80.0,
        "Watermark size in percent",
        Rc::new({
            let runtime = session.runtime.clone();
            let preview = preview.clone();
            move |fraction, continuous| {
                let fraction = fraction.clamp(0.02, 0.80);
                let mut runtime = runtime.borrow_mut();
                if (canvas_settings(&runtime.motion.watermark).size - fraction).abs() < 1e-9 {
                    return;
                }
                begin_watermark_edit(&mut runtime, continuous);
                runtime.motion.watermark.size = fraction;
                if continuous {
                    runtime.live_preview = true;
                }
                drop(runtime);
                preview.queue_draw();
            }
        }),
        Rc::new({
            let runtime = session.runtime.clone();
            let preview = preview.clone();
            move || end_live_preview(&runtime, &preview)
        }),
    );
    dimensions.append(&size_cell);

    let (inset_cell, set_inset_display) = compact_percent_cell(
        "Inset",
        watermark.inset * 100.0,
        0.0,
        45.0,
        "Watermark edge inset in percent",
        Rc::new({
            let runtime = session.runtime.clone();
            let preview = preview.clone();
            move |fraction, continuous| {
                let fraction = fraction.clamp(0.0, 0.45);
                let mut runtime = runtime.borrow_mut();
                if (canvas_settings(&runtime.motion.watermark).inset - fraction).abs() < 1e-9 {
                    return;
                }
                begin_watermark_edit(&mut runtime, continuous);
                runtime.motion.watermark.inset = fraction;
                if continuous {
                    runtime.live_preview = true;
                }
                drop(runtime);
                preview.queue_draw();
            }
        }),
        Rc::new({
            let runtime = session.runtime.clone();
            let preview = preview.clone();
            move || end_live_preview(&runtime, &preview)
        }),
    );
    dimensions.append(&inset_cell);
    details.append(&dimensions);
    details.append(&style_row);

    // ── Wiring ──

    let refresh_page: Rc<dyn Fn()> = Rc::new({
        let runtime = session.runtime.clone();
        let page = page.clone();
        let buttons = mode_buttons
            .each_ref()
            .map(|(mode, button)| (*mode, button.downgrade()));
        let clear = clear.downgrade();
        let picker_row = picker_row.downgrade();
        let text_row = text_row.downgrade();
        let details = details.downgrade();
        let appearance = appearance.downgrade();
        let pad_area = pad_widget;
        let set_size_display = set_size_display.clone();
        let set_inset_display = set_inset_display.clone();
        move || {
            let (Some(picker_row), Some(text_row), Some(clear)) =
                (picker_row.upgrade(), text_row.upgrade(), clear.upgrade())
            else {
                return;
            };
            let mark = canvas_settings(&runtime.borrow().motion.watermark);
            let (size, inset) = (mark.size, mark.inset);
            let has_image = mark.image_file_name.is_some();
            let mode = page.get();
            for (candidate, button) in &buttons {
                if *candidate == mode {
                    if let Some(button) = button.upgrade() {
                        button.set_active(true);
                    }
                }
            }
            picker_row.set_visible(mode.uses_image());
            text_row.set_visible(mode.uses_text());
            let has_text = mode.uses_text() && !mark.text.trim().is_empty();
            if let Some(details) = details.upgrade() {
                details.set_visible(
                    has_text || (mode.uses_image() && runtime.borrow().watermark_surface.is_some()),
                );
            }
            if let Some(appearance) = appearance.upgrade() {
                appearance.set_visible(
                    has_text || matches!(mark.style, WatermarkStyle::Glass | WatermarkStyle::Badge),
                );
            }
            clear.set_visible(has_image);
            clear.set_sensitive(has_image);
            // The controls follow the shared mark without rebuilding the panel.
            set_size_display(size * 100.0);
            set_inset_display(inset * 100.0);
            pad_area.queue_draw();
        }
    });

    let refresh_content: Rc<dyn Fn()> = Rc::new({
        let runtime = session.runtime.clone();
        let picker = picker.downgrade();
        let thumbnail = thumbnail.clone();
        let thumbnail_placeholder = thumbnail_placeholder.clone();
        let refresh_page = refresh_page.clone();
        move || {
            let Some(picker) = picker.upgrade() else {
                return;
            };
            let selected_name = runtime
                .try_borrow()
                .ok()
                .and_then(|runtime| runtime.motion.watermark.image_file_name.clone())
                .and_then(|path| {
                    std::path::Path::new(&path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_owned)
                });
            filename.set_text(selected_name.as_deref().unwrap_or(&t("Choose image…")));
            let empty_tooltip = t("Choose Watermark Image");
            picker.set_tooltip_text(Some(selected_name.as_deref().unwrap_or(&empty_tooltip)));
            let has_surface = runtime
                .try_borrow()
                .map(|runtime| runtime.watermark_surface.is_some())
                .unwrap_or(false);
            thumbnail.set_visible(has_surface);
            thumbnail.queue_draw();
            thumbnail_placeholder.set_visible(!has_surface);
            refresh_page();
        }
    });

    let select_page: Rc<dyn Fn(WatermarkMode)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let page = page.clone();
        let refresh_page = refresh_page.clone();
        move |mode| {
            if page.get() == mode {
                return;
            }
            page.set(mode);
            {
                let mut runtime = runtime.borrow_mut();
                begin_watermark_edit(&mut runtime, false);
                runtime.motion.watermark.mode = mode;
            }
            preview.queue_draw();
            refresh_page();
        }
    });

    for (mode, button) in mode_buttons {
        let select_page = select_page.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                select_page(mode);
            }
        });
    }

    for &(style, ref button) in &styles {
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let refresh = refresh_page.clone();
        button.connect_toggled(move |button| {
            if !button.is_active() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            if runtime.motion.watermark.style == style {
                return;
            }
            begin_watermark_edit(&mut runtime, false);
            runtime.motion.watermark.style = style;
            drop(runtime);
            refresh();
            preview.queue_draw();
        });
    }

    let apply_dark: Rc<dyn Fn(bool)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let refresh = refresh_page.clone();
        move |dark| {
            {
                let mut runtime = runtime.borrow_mut();
                if runtime.motion.watermark.dark == dark {
                    return;
                }
                begin_watermark_edit(&mut runtime, false);
                runtime.motion.watermark.dark = dark;
            }
            preview.queue_draw();
            refresh();
        }
    });
    light_button.connect_toggled({
        let apply_dark = apply_dark.clone();
        move |button| {
            if button.is_active() {
                apply_dark(false);
            }
        }
    });
    dark_button.connect_toggled({
        let apply_dark = apply_dark.clone();
        move |button| {
            if button.is_active() {
                apply_dark(true);
            }
        }
    });

    pad.connect_value_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        move |x, y| {
            let mut runtime = runtime.borrow_mut();
            if canvas_settings(&runtime.motion.watermark).position == (x, y) {
                return;
            }
            begin_watermark_edit(&mut runtime, true);
            runtime.motion.watermark.position = (x, y);
            runtime.live_preview = true;
            drop(runtime);
            preview.queue_draw();
        }
    });
    pad.connect_position_chosen({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        move |x, y| {
            let mut runtime = runtime.borrow_mut();
            if canvas_settings(&runtime.motion.watermark).position == (x, y) {
                return;
            }
            begin_watermark_edit(&mut runtime, false);
            runtime.motion.watermark.position = (x, y);
            drop(runtime);
            preview.queue_draw();
        }
    });
    pad.connect_interaction_ended({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        move || end_live_preview(&runtime, &preview)
    });

    let text_changed = text_entry.connect_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let page = page.clone();
        let refresh_page = refresh_page.clone();
        move |entry| {
            let text = entry.text().to_string();
            let page_mode = page.get();
            {
                let mut runtime = runtime.borrow_mut();
                if runtime.motion.watermark.text == text {
                    return;
                }
                begin_watermark_edit(&mut runtime, true);
                if !text.trim().is_empty() && page_mode == WatermarkMode::Image {
                    page.set(WatermarkMode::ImageText);
                }
                runtime.motion.watermark.text = text;
                runtime.motion.watermark.mode = page.get();
            }
            preview.queue_draw();
            refresh_page();
        }
    });

    let chooser_slot = Rc::new(RefCell::new(None::<FileChooserNative>));
    picker.connect_clicked({
        let window = window.downgrade();
        let session = session.clone();
        let preview = preview.clone();
        let refresh_content = refresh_content.clone();
        let page = page.clone();
        let chooser_slot = chooser_slot.clone();
        move |_| {
            if chooser_slot.borrow().is_some() {
                return;
            }
            let chooser = FileChooserNative::new(
                Some(&t("Choose Watermark Image")),
                window.upgrade().as_ref(),
                FileChooserAction::Open,
                Some(&t("Choose")),
                Some(&t("Cancel")),
            );
            let filter = FileFilter::new();
            filter.set_name(Some(&t("Images")));
            for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
                filter.add_pattern(pattern);
            }
            chooser.add_filter(&filter);
            let session = session.clone();
            let preview = preview.clone();
            let refresh_content = refresh_content.clone();
            let page = page.clone();
            let chooser_slot_response = Rc::downgrade(&chooser_slot);
            chooser.connect_response(move |dialog, response| {
                let path = (response == ResponseType::Accept)
                    .then(|| dialog.file().and_then(|file| file.path()))
                    .flatten();
                dialog.destroy();
                if let Some(slot) = chooser_slot_response.upgrade() {
                    slot.borrow_mut().take();
                }
                let Some(path) = path else {
                    return;
                };
                let path = path.to_string_lossy().into_owned();
                let surface = super::super::motion_render::load_motion_background_preview_surface(
                    &path,
                    super::super::background_panel::PREVIEW_BACKGROUND_MAX_EDGE,
                );
                let Some(surface) = surface else {
                    return;
                };
                if page.get() == WatermarkMode::Text {
                    page.set(WatermarkMode::ImageText);
                }
                {
                    let mut runtime = session.runtime.borrow_mut();
                    begin_watermark_edit(&mut runtime, false);
                    runtime.motion.watermark.image_file_name = Some(path);
                    runtime.watermark_surface = Some(surface);
                    runtime.motion.watermark.mode = page.get();
                }
                refresh_content();
                preview.queue_draw();
            });
            *chooser_slot.borrow_mut() = Some(chooser.clone());
            chooser.show();
        }
    });

    clear.connect_clicked({
        let session = session.clone();
        let preview = preview.clone();
        let refresh_content = refresh_content.clone();
        let page = page.clone();
        move |_| {
            let mut runtime = session.runtime.borrow_mut();
            if runtime.motion.watermark.image_file_name.is_none() {
                return;
            }
            let target = if runtime.motion.watermark.text.trim().is_empty() {
                WatermarkMode::Image
            } else {
                WatermarkMode::Text
            };
            begin_watermark_edit(&mut runtime, false);
            runtime.motion.watermark.image_file_name = None;
            runtime.watermark_surface = None;
            runtime.motion.watermark.mode = target;
            drop(runtime);
            page.set(target);
            refresh_content();
            preview.queue_draw();
        }
    });

    // Static and Motion build separate inspectors around one mark. Refresh
    // on restore, undo and mode changes without writing stale fields back.
    refresh_content();
    panel.add_tick_callback({
        let runtime = session.runtime.clone();
        let previous = RefCell::new(None::<MotionWatermark>);
        move |_, _| {
            let mark = {
                let Ok(runtime) = runtime.try_borrow() else {
                    return glib::ControlFlow::Continue;
                };
                let current = &runtime.motion.watermark;
                if previous.borrow().as_ref() == Some(current) {
                    return glib::ControlFlow::Continue;
                }
                previous.replace(Some(current.clone()));
                canvas_settings(current)
            };
            page.set(mark.mode);
            if text_entry.text() != mark.text {
                text_entry.block_signal(&text_changed);
                text_entry.set_text(&mark.text);
                text_entry.unblock_signal(&text_changed);
            }
            for (style, button) in &styles {
                if *style == mark.style {
                    button.set_active(true);
                }
                if let Some(sample) = button.child() {
                    sample.queue_draw();
                }
            }
            if mark.dark {
                dark_button.set_active(true);
            } else {
                light_button.set_active(true);
            }
            refresh_content();
            glib::ControlFlow::Continue
        }
    });

    panel
}

pub(super) fn canvas_settings(mark: &MotionWatermark) -> MotionWatermark {
    let mut settings = mark.clone();
    if !mark.canvas && mark.image_file_name.is_none() && mark.text.is_empty() {
        settings.mode = WatermarkMode::ImageText;
        settings.size = 0.14;
        settings.inset = 0.05;
        settings.position = (0.5, 1.0);
    }
    settings.canvas = true;
    settings
}

fn begin_watermark_edit(runtime: &mut super::MotionRuntime, continuous: bool) {
    if continuous {
        runtime.begin_motion_edit();
    } else {
        runtime.begin_motion_command();
    }
    // Opening the inspector is read-only. An explicit edit also restores
    // marks saved with the old disabled flag.
    runtime.motion.watermark.enabled = true;
    if !runtime.motion.watermark.canvas {
        runtime.motion.watermark = canvas_settings(&runtime.motion.watermark);
    }
}

/// Render each option's name in its own finish. The larger position pad is
/// the only sample that needs the user's text or image.
fn style_choice(
    style: WatermarkStyle,
    name: &str,
    runtime: Rc<RefCell<super::MotionRuntime>>,
) -> ToggleButton {
    use super::super::motion_render::{paint_canvas_watermark, MotionStage};
    let button = ToggleButton::new();
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.add_css_class("editor-mark-style");
    button.update_property(&[gtk4::accessible::Property::Label(name)]);
    let area = DrawingArea::new();
    area.set_content_height(ui_px(40.0));
    area.set_can_target(false);
    let name = name.to_owned();
    area.set_draw_func(move |_, cr, width, height| {
        let Ok(runtime) = runtime.try_borrow() else {
            return;
        };
        let dark = runtime.motion.watermark.dark;
        let selected = runtime.motion.watermark.style == style;
        let (w, h) = (f64::from(width), f64::from(height));
        let base = if dark { 0.84 } else { 0.21 };
        cr.set_source_rgb(base, base, base);
        crate::capture::editor::render::rounded_rect_path(cr, 0.0, 0.0, w, h, ui_px_f(8.0));
        let _ = cr.fill();
        let sample = MotionWatermark {
            enabled: true,
            canvas: true,
            style,
            dark,
            text: name.clone(),
            mode: WatermarkMode::Text,
            position: (0.5, 0.5),
            inset: 0.0,
            size: (ui_px_f(68.0) / w.max(1.0)).min(0.8),
            ..Default::default()
        };
        paint_canvas_watermark(cr, MotionStage::rect_at(0.0, 0.0, w, h), &sample, None);
        if selected {
            cr.set_source_rgb(1.0, 0.404, 0.051);
            cr.arc(
                w - ui_px_f(8.0),
                ui_px_f(8.0),
                ui_px_f(2.5),
                0.0,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
        }
    });
    button.set_child(Some(&area));
    button
}

fn end_live_preview(runtime: &Rc<RefCell<super::MotionRuntime>>, preview: &DrawingArea) {
    let was_live = {
        let mut runtime = runtime.borrow_mut();
        let was_live = runtime.live_preview;
        runtime.live_preview = false;
        was_live
    };
    if was_live {
        preview.queue_draw();
    }
}

fn text_glyph_icon() -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(18.0));
    area.set_content_height(ui_px(18.0));
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(|widget, cr, width, height| {
        let color = widget.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            0.58,
        );
        cr.select_font_face(
            "Sans",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(f64::from(height) * 0.68);
        cr.move_to(2.0, f64::from(height) * 0.82);
        cr.show_text("A").ok();
        cr.set_line_width(ui_px_f(1.4));
        cr.move_to(f64::from(width) * 0.76, f64::from(height) * 0.18);
        cr.line_to(f64::from(width) * 0.76, f64::from(height) * 0.82);
        cr.stroke().ok();
    });
    area
}

fn tone_button(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(&t(label));
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button
}

fn control_label(label: &str) -> Label {
    let label = Label::new(Some(&t(label)));
    label.add_css_class("editor-frame-style-label");
    label.set_xalign(0.5);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_max_width_chars(10);
    label
}

/// A compact editable percent field: no spinner, so the minimum width stays
/// inside the 210px inspector. Typing commits on Enter or focus loss; a
/// vertical drag and the scroll wheel adjust the value live.
fn compact_percent_cell(
    title: &str,
    initial_percent: f64,
    min_percent: f64,
    max_percent: f64,
    tooltip: &str,
    on_change: Rc<dyn Fn(f64, bool)>,
    on_end: Rc<dyn Fn()>,
) -> (GtkBox, Rc<dyn Fn(f64)>) {
    let cell = GtkBox::new(Orientation::Horizontal, ui_px(5.0));
    cell.set_hexpand(true);
    let label = control_label(title);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    cell.append(&label);
    let field = GtkBox::new(Orientation::Horizontal, 0);
    field.add_css_class("editor-motion-content-field");
    field.set_size_request(ui_px(58.0), ui_px(35.0));
    field.set_valign(Align::Center);

    let entry = Entry::new();
    let value = Rc::new(Cell::new(initial_percent.clamp(min_percent, max_percent)));
    entry.update_property(&[gtk4::accessible::Property::Label(&t(tooltip))]);
    entry.set_text(&format!("{:.0}", value.get()));
    entry.set_width_chars(3);
    entry.set_max_width_chars(4);
    gtk4::prelude::EditableExt::set_alignment(&entry, 0.5);
    entry.set_has_frame(false);
    entry.set_hexpand(true);
    entry.set_valign(Align::Center);
    entry.set_tooltip_text(Some(&t(tooltip)));
    field.append(&entry);
    let unit = Label::new(Some("%"));
    unit.add_css_class("dim-label");
    unit.set_margin_end(ui_px(7.0));
    field.append(&unit);
    cell.append(&field);

    let commit: Rc<dyn Fn(f64, bool)> = Rc::new({
        let entry = entry.downgrade();
        let value = value.clone();
        let on_change = on_change.clone();
        move |percent, continuous| {
            let percent = percent.clamp(min_percent, max_percent);
            value.set(percent);
            if let Some(entry) = entry.upgrade() {
                entry.set_text(&format!("{:.0}", percent));
            }
            on_change(percent / 100.0, continuous);
        }
    });

    let commit_typed: Rc<dyn Fn()> = Rc::new({
        let entry = entry.downgrade();
        let value = value.clone();
        let commit = commit.clone();
        move || {
            let Some(entry) = entry.upgrade() else {
                return;
            };
            let text = entry.text().to_string();
            match text.trim().parse::<f64>() {
                Ok(percent) if percent.is_finite() => commit(percent, false),
                _ => entry.set_text(&format!("{:.0}", value.get())),
            }
        }
    });
    entry.connect_activate({
        let commit_typed = commit_typed.clone();
        move |_| commit_typed()
    });
    let focus = EventControllerFocus::new();
    focus.connect_leave({
        let commit_typed = commit_typed.clone();
        move |_| commit_typed()
    });
    entry.add_controller(focus.clone());

    let drag = GestureDrag::new();
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    drag.set_button(1);
    let drag_start = Rc::new(Cell::new(0.0));
    drag.connect_drag_begin({
        let value = value.clone();
        let drag_start = drag_start.clone();
        move |_, _, _| drag_start.set(value.get())
    });
    drag.connect_drag_update({
        let drag_start = drag_start.clone();
        let commit = commit.clone();
        move |gesture, dx, dy| {
            if dy.abs() < 3.0 || dy.abs() < dx.abs() {
                return;
            }
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            commit(drag_start.get() - (dy / 3.0).round(), true);
        }
    });
    drag.connect_drag_end({
        let on_end = on_end.clone();
        move |_, _, _| on_end()
    });
    entry.add_controller(drag);

    let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll({
        let value = value.clone();
        let commit = commit.clone();
        let on_end = on_end.clone();
        let step = 1.0;
        move |_, _dx, dy| {
            if dy.abs() < f64::EPSILON {
                return glib::Propagation::Proceed;
            }
            commit(value.get() - dy * step, true);
            on_end();
            glib::Propagation::Stop
        }
    });
    entry.add_controller(scroll);

    let set_display: Rc<dyn Fn(f64)> = Rc::new({
        let entry = entry.downgrade();
        let value = value.clone();
        move |percent| {
            let percent = percent.clamp(min_percent, max_percent);
            value.set(percent);
            if let Some(entry) = entry.upgrade() {
                if !focus.contains_focus() {
                    let display = format!("{percent:.0}");
                    if entry.text() != display {
                        entry.set_text(&display);
                    }
                }
            }
        }
    });

    (cell, set_display)
}

fn paint_thumbnail_surface(cr: &Context, width: i32, height: i32, surface: &ImageSurface) {
    let source_w = surface.width().max(1) as f64;
    let source_h = surface.height().max(1) as f64;
    let scale = (f64::from(width) / source_w).min(f64::from(height) / source_h);
    let _ = cr.save();
    crate::capture::editor::render::rounded_rect_path(
        cr,
        0.0,
        0.0,
        f64::from(width),
        f64::from(height),
        7.0,
    );
    cr.clip();
    cr.translate(
        (f64::from(width) - source_w * scale) * 0.5,
        (f64::from(height) - source_h * scale) * 0.5,
    );
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}
