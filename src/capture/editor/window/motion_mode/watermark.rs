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
use crate::capture::editor::window::motion_render::{paint_canvas_watermark, MotionStage};
use crate::i18n::t;
use crate::recording::editor::model::{MotionWatermark, WatermarkMode, WatermarkStyle};

use super::session::MotionSession;
use super::watermark_pad::MotionWatermarkPad;

const PAGE_ORDER: [WatermarkMode; 3] = [
    WatermarkMode::ImageText,
    WatermarkMode::Image,
    WatermarkMode::Text,
];
const STYLE_ORDER: [WatermarkStyle; 4] = [
    WatermarkStyle::Default,
    WatermarkStyle::Shadow,
    WatermarkStyle::Glass,
    WatermarkStyle::Badge,
];
const STYLE_LABELS: [&str; 4] = ["Default", "Shadow", "Glass", "Badge"];
/// Four tiles and three 6px gaps have to fit the 190px the panel body
/// leaves inside the 210px sidebar.
const STYLE_TILE_EDGE: i32 = 42;
const STYLE_TILE_RADIUS: f64 = 10.0;
const STYLE_SAMPLE_LEFT_INSET: f64 = 6.0;
/// Wider than a tile so pango lays the whole wordmark out and the tile's own
/// clip crops it, instead of the renderer ellipsizing it before the crop.
const STYLE_SAMPLE_STAGE_WIDTH: f64 = 132.0;
const STYLE_SAMPLE_STAGE_HEIGHT: f64 = 36.0;
/// The stage height caps the font at 12px, which draws the logo at 15px, and
/// the budget is small enough that pango also narrows the wordmark to about
/// 10px instead of ellipsizing it.
const STYLE_SAMPLE_SIZE: f64 = 0.50;
const STYLE_LOGO_EDGE: u32 = 32;
const STYLE_LOGO_PNG: &[u8] = include_bytes!("../../../../../media/apexshot-logo-400.png");

/// Watermark coordinates are normalized to the canvas so placement remains
/// stable between static and motion previews and exports.
///
/// The page keeps the picker and the text field on every mode so an upload on
/// the Text page and typing on the Image page both have a way to reach the
/// combined mode. Nothing here stores a sample: the carousel shows the current
/// resource and wordmark, and the style tiles draw their own previews.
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

    let body = GtkBox::new(Orientation::Vertical, 10);
    body.set_hexpand(true);
    section.append(&body);

    let initial_page = watermark.mode;
    let page = Rc::new(Cell::new(initial_page));
    let active_dot = Rc::new(Cell::new(page_index(initial_page)));

    // ── Mode carousel ──
    let carousel = GtkBox::new(Orientation::Vertical, 4);
    let carousel_row = GtkBox::new(Orientation::Horizontal, 6);
    let prev = nav_button(
        icon_names::custom::CHEVRON_LEFT_SYMBOLIC,
        "Previous watermark mode",
    );
    let next = nav_button(
        icon_names::shipped::CHEVRON_RIGHT_REGULAR,
        "Next watermark mode",
    );
    let carousel_content = GtkBox::new(Orientation::Horizontal, 6);
    carousel_content.set_hexpand(true);
    carousel_content.set_halign(Align::Center);
    carousel_content.set_valign(Align::Center);
    carousel_content.set_can_target(false);

    // An uploaded mark is shown as itself; with nothing uploaded, the mode
    // shows a plain symbolic image icon instead of placeholder artwork.
    let carousel_image = DrawingArea::new();
    carousel_image.set_content_width(ui_px(22.0));
    carousel_image.set_content_height(ui_px(22.0));
    carousel_image.set_valign(Align::Center);
    carousel_image.set_can_target(false);
    carousel_image.set_visible(false);
    carousel_image.set_draw_func({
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

    let carousel_icon = Image::from_icon_name("image-x-generic-symbolic");
    carousel_icon.set_pixel_size(ui_px(15.0));
    carousel_icon.set_valign(Align::Center);
    carousel_icon.set_can_target(false);
    carousel_icon.add_css_class("dim-label");

    let carousel_label = Label::new(Some(&t("Watermark")));
    carousel_label.set_valign(Align::Center);
    carousel_label.set_xalign(0.5);
    carousel_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    carousel_label.set_max_width_chars(14);
    carousel_label.set_single_line_mode(true);
    carousel_label.set_can_target(false);
    let label_attributes = gtk4::pango::AttrList::new();
    label_attributes.insert(gtk4::pango::AttrInt::new_weight(
        gtk4::pango::Weight::Normal,
    ));
    label_attributes.insert(gtk4::pango::AttrSize::new_size_absolute(
        13 * gtk4::pango::SCALE,
    ));
    carousel_label.set_attributes(Some(&label_attributes));

    carousel_content.append(&carousel_image);
    carousel_content.append(&carousel_icon);
    carousel_content.append(&carousel_label);

    carousel_row.append(&prev);
    carousel_row.append(&carousel_content);
    carousel_row.append(&next);
    carousel.append(&carousel_row);

    let dots = DrawingArea::new();
    dots.set_content_width(ui_px(40.0));
    dots.set_content_height(ui_px(8.0));
    dots.set_halign(Align::Center);
    dots.set_can_target(false);
    dots.set_draw_func({
        let active_dot = active_dot.clone();
        move |widget, cr, width, height| {
            let color = widget.color();
            let active = active_dot.get();
            let gap = 9.0;
            let start = (f64::from(width) - gap * 2.0) * 0.5;
            for index in 0..PAGE_ORDER.len() {
                let selected = index == active;
                cr.set_source_rgba(
                    f64::from(color.red()),
                    f64::from(color.green()),
                    f64::from(color.blue()),
                    if selected { 0.9 } else { 0.26 },
                );
                cr.arc(
                    start + index as f64 * gap,
                    f64::from(height) * 0.5,
                    if selected { 2.6 } else { 1.8 },
                    0.0,
                    std::f64::consts::TAU,
                );
                cr.fill().ok();
            }
        }
    });
    carousel.append(&dots);
    body.append(&carousel);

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
    picker.add_css_class("recording-editor-bg-image-row");
    picker.set_has_frame(false);
    picker.set_hexpand(true);
    picker.set_tooltip_text(Some(
        selected_name
            .as_deref()
            .unwrap_or(&t("Choose Watermark Image")),
    ));
    let picker_inner = GtkBox::new(Orientation::Horizontal, 8);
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
    let name_label = Label::new(Some(
        selected_name.as_deref().unwrap_or(&t("Select image...")),
    ));
    name_label.set_hexpand(true);
    name_label.set_xalign(0.0);
    name_label.set_valign(Align::Center);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    let folder = Image::from_icon_name(icon_names::shipped::FOLDER_OPEN_REGULAR);
    folder.set_pixel_size(ui_px(13.0));
    folder.set_valign(Align::Center);
    picker_inner.append(&thumbnail);
    picker_inner.append(&thumbnail_placeholder);
    picker_inner.append(&name_label);
    picker_inner.append(&folder);
    picker.set_child(Some(&picker_inner));
    picker_row.append(&picker);

    let clear = Button::new();
    clear.set_has_frame(false);
    clear.add_css_class("editor-footer-icon-button");
    clear.set_size_request(ui_px(28.0), ui_px(28.0));
    clear.set_valign(Align::Center);
    let clear_icon = Image::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    clear_icon.set_pixel_size(ui_px(14.0));
    clear.set_child(Some(&clear_icon));
    clear.set_tooltip_text(Some(&t("Remove the watermark image")));
    clear.set_sensitive(selected_name.is_some());
    clear.set_visible(selected_name.is_some());
    picker_row.append(&clear);
    body.append(&picker_row);

    // ── Text entry ──
    let text_row = GtkBox::new(Orientation::Horizontal, 6);
    text_row.add_css_class("editor-motion-content-field");
    text_row.set_size_request(-1, ui_px(34.0));
    text_row.set_valign(Align::Center);
    let text_glyph = text_glyph_icon();
    text_glyph.set_margin_start(ui_px(9.0));
    let text_entry = Entry::new();
    text_entry.set_has_frame(false);
    text_entry.set_hexpand(true);
    text_entry.set_valign(Align::Center);
    text_entry.set_placeholder_text(Some(&t("Watermark")));
    text_entry.set_width_chars(8);
    text_entry.set_max_width_chars(24);
    text_entry.set_text(&watermark.text);
    text_entry.set_tooltip_text(Some(&t("Watermark text")));
    text_row.append(&text_glyph);
    text_row.append(&text_entry);
    body.append(&text_row);

    // ── Style tiles ──
    let style_row = GtkBox::new(Orientation::Horizontal, 6);
    style_row.set_homogeneous(true);
    style_row.set_hexpand(true);
    // The sample wordmark uses the shipped mark; decode it once for the whole
    // panel so drawing a tile never touches disk.
    let style_logo = style_logo_surface();
    let style_buttons: Rc<RefCell<Vec<(WatermarkStyle, ToggleButton)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let tile_areas: Rc<Vec<DrawingArea>> = Rc::new(
        STYLE_ORDER
            .iter()
            .enumerate()
            .map(|(index, style)| {
                let (button, area) =
                    style_tile(*style, session.runtime.clone(), style_logo.clone());
                style_buttons.borrow_mut().push((*style, button.clone()));
                let cell = GtkBox::new(Orientation::Vertical, 4);
                cell.add_css_class("editor-frame-tile-cell");
                cell.set_hexpand(true);
                cell.set_halign(Align::Fill);
                button.set_halign(Align::Center);
                cell.append(&button);
                // Both label classes exist across the two Motion style
                // sheets; whichever sheet is installed styles the caption.
                let label = Label::new(Some(&t(STYLE_LABELS[index])));
                label.add_css_class("editor-frame-tile-label");
                label.add_css_class("editor-frame-style-label");
                label.set_xalign(0.5);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                label.set_max_width_chars(8);
                cell.append(&label);
                style_row.append(&cell);
                area
            })
            .collect(),
    );
    let first_style: Option<ToggleButton> = style_buttons
        .borrow()
        .first()
        .map(|(_, button)| button.clone());
    if let Some(first_style) = first_style {
        for (_, button) in style_buttons.borrow().iter().skip(1) {
            button.set_group(Some(&first_style));
        }
    }
    for (style, button) in style_buttons.borrow().iter() {
        if *style == watermark.style {
            button.set_active(true);
        }
    }
    body.append(&style_row);

    // ── Light / Dark ──
    let tone_row = GtkBox::new(Orientation::Horizontal, 0);
    tone_row.add_css_class("recording-editor-bg-tabs");
    tone_row.set_homogeneous(true);
    tone_row.set_hexpand(true);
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
    body.append(&tone_row);

    // ── Position / Size / Inset ──
    let (pad, pad_widget) = MotionWatermarkPad::new(session.runtime.clone());
    let controls = GtkBox::new(Orientation::Horizontal, 6);
    controls.set_homogeneous(true);
    controls.set_hexpand(true);

    let position_cell = GtkBox::new(Orientation::Vertical, 3);
    position_cell.add_css_class("editor-frame-tile-cell");
    position_cell.set_hexpand(true);
    let position_field = GtkBox::new(Orientation::Horizontal, 0);
    position_field.add_css_class("editor-motion-content-field");
    position_field.set_hexpand(true);
    position_field.set_size_request(-1, ui_px(54.0));
    position_field.set_valign(Align::Center);
    pad_widget.set_hexpand(true);
    position_field.append(&pad_widget);
    position_cell.append(&position_field);
    position_cell.append(&control_label("Position"));
    controls.append(&position_cell);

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
    controls.append(&size_cell);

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
    controls.append(&inset_cell);
    body.append(&controls);

    // ── Wiring ──

    let refresh_page: Rc<dyn Fn()> = Rc::new({
        let runtime = session.runtime.clone();
        let page = page.clone();
        let active_dot = active_dot.clone();
        let dots = dots.clone();
        let prev = prev.downgrade();
        let next = next.downgrade();
        let clear = clear.downgrade();
        let carousel_image = carousel_image.clone();
        let carousel_icon = carousel_icon.clone();
        let carousel_label = carousel_label.clone();
        let pad_area = pad_widget;
        let set_size_display = set_size_display.clone();
        let set_inset_display = set_inset_display.clone();
        move || {
            let (Some(prev), Some(next), Some(clear)) =
                (prev.upgrade(), next.upgrade(), clear.upgrade())
            else {
                return;
            };
            let index = page_index(page.get());
            active_dot.set(index);
            dots.queue_draw();
            prev.set_sensitive(index > 0);
            next.set_sensitive(index + 1 < PAGE_ORDER.len());
            let (has_image, text, has_surface, size, inset) = runtime
                .try_borrow()
                .map(|runtime| {
                    let watermark = canvas_settings(&runtime.motion.watermark);
                    (
                        watermark.image_file_name.is_some(),
                        watermark.text,
                        runtime.watermark_surface.is_some(),
                        watermark.size,
                        watermark.inset,
                    )
                })
                .unwrap_or((false, String::new(), false, 0.0, 0.0));
            let mode = page.get();
            let empty_text = t("Watermark");
            carousel_label.set_text(if text.trim().is_empty() {
                empty_text.as_str()
            } else {
                text.as_str()
            });
            carousel_label.set_visible(mode.uses_text());
            let show_image = mode.uses_image() && has_surface;
            carousel_image.set_visible(show_image);
            if show_image {
                carousel_image.queue_draw();
            }
            carousel_icon.set_visible(mode.uses_image() && !has_surface);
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
        let name_label = name_label.clone();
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
            let empty = t("Select image...");
            name_label.set_text(selected_name.as_deref().unwrap_or(&empty));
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

    prev.connect_clicked({
        let page = page.clone();
        let select_page = select_page.clone();
        move |_| {
            let index = page_index(page.get());
            if index > 0 {
                select_page(PAGE_ORDER[index - 1]);
            }
        }
    });
    next.connect_clicked({
        let page = page.clone();
        let select_page = select_page.clone();
        move |_| {
            let index = page_index(page.get());
            if index + 1 < PAGE_ORDER.len() {
                select_page(PAGE_ORDER[index + 1]);
            }
        }
    });

    let select_style: Rc<dyn Fn(WatermarkStyle)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let tile_areas = tile_areas.clone();
        move |style| {
            {
                let mut runtime = runtime.borrow_mut();
                if runtime.motion.watermark.style == style {
                    return;
                }
                begin_watermark_edit(&mut runtime, false);
                runtime.motion.watermark.style = style;
            }
            for area in tile_areas.iter() {
                area.queue_draw();
            }
            preview.queue_draw();
        }
    });
    for (style, button) in style_buttons.borrow().iter() {
        button.connect_toggled({
            let select_style = select_style.clone();
            let style = *style;
            move |button| {
                if button.is_active() {
                    select_style(style);
                }
            }
        });
    }

    let apply_dark: Rc<dyn Fn(bool)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let tile_areas = tile_areas.clone();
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
            for area in tile_areas.iter() {
                area.queue_draw();
            }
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
    refresh_page();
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
            for (style, button) in style_buttons.borrow().iter() {
                if *style == mark.style {
                    button.set_active(true);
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

fn page_index(mode: WatermarkMode) -> usize {
    PAGE_ORDER
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or(0)
}

/// Decode and pre-scale the shipped mark once per panel. The renderer draws
/// it at roughly 15px, so a small cached surface avoids both per-frame I/O
/// and a 400px downscale on every tile repaint.
fn style_logo_surface() -> Option<ImageSurface> {
    let decoded = image::load_from_memory(STYLE_LOGO_PNG).ok()?.into_rgba8();
    let scaled = image::imageops::resize(
        &decoded,
        STYLE_LOGO_EDGE,
        STYLE_LOGO_EDGE,
        image::imageops::FilterType::Lanczos3,
    );
    crate::capture::editor::render::rgba_image_to_surface(&scaled)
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

fn nav_button(icon: &str, tooltip: &str) -> Button {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("editor-footer-icon-button");
    button.set_size_request(ui_px(28.0), ui_px(28.0));
    button.set_valign(Align::Center);
    let image = Image::from_icon_name(icon);
    image.set_pixel_size(ui_px(14.0));
    button.set_child(Some(&image));
    button.set_tooltip_text(Some(&t(tooltip)));
    button
}

fn tone_button(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(&t(label));
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button
}

fn style_tile(
    style: WatermarkStyle,
    runtime: Rc<RefCell<super::MotionRuntime>>,
    logo: Option<ImageSurface>,
) -> (ToggleButton, DrawingArea) {
    let button = ToggleButton::new();
    button.set_has_frame(false);
    button.set_size_request(STYLE_TILE_EDGE, STYLE_TILE_EDGE);
    button.add_css_class("editor-frame-style-tile");
    button.set_tooltip_text(Some(&t("Watermark style")));
    let area = DrawingArea::new();
    area.set_content_width(STYLE_TILE_EDGE);
    area.set_content_height(STYLE_TILE_EDGE);
    area.set_can_target(false);
    area.set_draw_func(move |widget, cr, width, height| {
        let (dark, active) = runtime
            .try_borrow()
            .map(|runtime| {
                let watermark = &runtime.motion.watermark;
                (watermark.dark, watermark.style == style)
            })
            .unwrap_or((false, false));
        let tile_w = f64::from(width.max(1));
        let tile_h = f64::from(height.max(1));
        let stage_w = STYLE_SAMPLE_STAGE_WIDTH.max(tile_w);
        let stage_h = STYLE_SAMPLE_STAGE_HEIGHT.min(tile_h);
        let stage_y = (tile_h - stage_h) * 0.5;
        let _ = cr.save();
        crate::capture::editor::render::rounded_rect_path(
            cr,
            2.5,
            2.5,
            tile_w - 5.0,
            tile_h - 5.0,
            STYLE_TILE_RADIUS,
        );
        cr.set_source_rgb(0.10, 0.19, 0.45);
        cr.fill_preserve().ok();
        cr.clip();
        let mut sample = MotionWatermark::default();
        sample.enabled = true;
        sample.canvas = true;
        sample.mode = WatermarkMode::ImageText;
        sample.style = style;
        sample.dark = dark;
        sample.text = "ApexShot".into();
        sample.size = STYLE_SAMPLE_SIZE;
        // A zero x position pins the mark's left edge to the inset margin, so
        // the sample begins just inside the tile and its tail falls off the
        // right edge.
        sample.inset = (STYLE_SAMPLE_LEFT_INSET / stage_w.min(stage_h)).clamp(0.0, 0.45);
        sample.position = (0.0, 0.5);
        paint_canvas_watermark(
            cr,
            MotionStage::rect_at(0.0, stage_y, stage_w, stage_h),
            &sample,
            logo.as_ref(),
        );
        let _ = cr.restore();
        if active {
            draw_style_tile_selection_ring(widget, cr, width, height);
        }
    });
    button.set_child(Some(&area));
    (button, area)
}

/// Keep a narrow gap between the preview and its selection ring.
fn draw_style_tile_selection_ring(widget: &DrawingArea, cr: &Context, width: i32, height: i32) {
    let color = widget.color();
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    let inset = 0.5;
    crate::capture::editor::render::rounded_rect_path(
        cr,
        inset,
        inset,
        (width - inset * 2.0).max(1.0),
        (height - inset * 2.0).max(1.0),
        STYLE_TILE_RADIUS + 2.0,
    );
    cr.set_source_rgba(
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
        0.9,
    );
    cr.set_line_width(ui_px_f(1.0));
    cr.stroke().ok();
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
    let cell = GtkBox::new(Orientation::Vertical, 3);
    cell.add_css_class("editor-frame-tile-cell");
    cell.set_hexpand(true);

    let field = GtkBox::new(Orientation::Horizontal, 0);
    field.add_css_class("editor-motion-content-field");
    field.set_hexpand(true);
    field.set_size_request(-1, ui_px(54.0));
    field.set_valign(Align::Center);

    let entry = Entry::new();
    let value = Rc::new(Cell::new(initial_percent.clamp(min_percent, max_percent)));
    entry.set_text(&format!("{:.0}", value.get()));
    entry.set_width_chars(3);
    entry.set_max_width_chars(4);
    gtk4::prelude::EditableExt::set_alignment(&entry, 0.5);
    entry.set_has_frame(false);
    entry.set_hexpand(true);
    entry.set_valign(Align::Center);
    entry.set_tooltip_text(Some(&t(tooltip)));
    field.append(&entry);
    cell.append(&field);
    cell.append(&control_label(title));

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
