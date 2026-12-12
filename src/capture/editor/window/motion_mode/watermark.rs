use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::cairo::{Context, ImageSurface};
use gtk4::{
    glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, DrawingArea, Entry,
    EventControllerFocus, EventControllerScroll, EventControllerScrollFlags, FileChooserAction,
    FileChooserNative, FileFilter, GestureDrag, Image, Label, Orientation, ResponseType, Switch,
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

/// Watermark state is a dedicated Motion layer, not part of the background
/// or card Appearance snapshot. Coordinates are normalized to the canvas so
/// the chosen placement remains stable between preview and MP4 export.
///
/// The page keeps the picker and the text field on every mode so an upload on
/// the Text page and typing on the Image page both have a way to reach the
/// combined mode. Nothing here stores a sample: the carousel and the style
/// tiles draw a placeholder only for their own previews.
pub(in crate::capture::editor::window) fn build_motion_watermark_panel(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
) -> GtkBox {
    let watermark = canvas_settings(&session.runtime.borrow().motion.watermark);
    let panel = GtkBox::new(Orientation::Vertical, 12);
    panel.add_css_class("editor-inspector-placeholder-shell");
    panel.add_css_class("editor-motion-inspector");
    panel.add_css_class("editor-motion-tool-page");
    panel.add_css_class("editor-motion-watermark-section");
    panel.set_hexpand(false);
    panel.set_vexpand(false);

    let section = GtkBox::new(Orientation::Vertical, 10);
    section.add_css_class("editor-motion-settings-section");
    panel.append(&section);

    // Header: the title carries the enable switch, so turning the layer off
    // never loses the image, text, style, or placement behind it.
    let header = GtkBox::new(Orientation::Horizontal, 8);
    header.set_hexpand(true);
    let glyph = droplet_icon();
    let title = Label::new(Some(&t("Watermark")));
    title.add_css_class("editor-inspector-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_valign(Align::Center);
    let enable = Switch::new();
    enable.set_valign(Align::Center);
    enable.set_active(watermark.enabled);
    enable.set_tooltip_text(Some(&t("Show the watermark")));
    header.append(&glyph);
    header.append(&title);
    header.append(&enable);
    section.append(&header);

    let body = GtkBox::new(Orientation::Vertical, 10);
    body.set_hexpand(true);
    body.set_visible(watermark.enabled);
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
    let carousel_preview = DrawingArea::new();
    carousel_preview.set_hexpand(true);
    carousel_preview.set_content_height(34);
    carousel_preview.set_valign(Align::Center);
    carousel_preview.set_can_target(false);
    carousel_preview.set_draw_func({
        let runtime = session.runtime.clone();
        let page = page.clone();
        move |widget, cr, width, height| {
            let (actual, image) = {
                let Ok(runtime) = runtime.try_borrow() else {
                    return;
                };
                (
                    runtime.motion.watermark.clone(),
                    runtime.watermark_surface.clone(),
                )
            };
            let mut sample = actual;
            sample.mode = page.get();
            if sample.text.trim().is_empty() {
                sample.text = t("Watermark");
            }
            // Placeholder artwork belongs only to the sidebar.
            let image = image.or_else(|| {
                if !sample.mode.uses_image() {
                    return None;
                }
                let surface = ImageSurface::create(gtk4::cairo::Format::ARgb32, 32, 32).ok()?;
                let context = Context::new(&surface).ok()?;
                paint_empty_thumbnail(widget, &context, 32, 32);
                Some(surface)
            });
            paint_sample(cr, width, height, &sample, image.as_ref());
        }
    });
    carousel_row.append(&prev);
    carousel_row.append(&carousel_preview);
    carousel_row.append(&next);
    carousel.append(&carousel_row);

    let dots = DrawingArea::new();
    dots.set_content_width(40);
    dots.set_content_height(8);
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
    thumbnail.set_content_width(28);
    thumbnail.set_content_height(28);
    thumbnail.set_valign(Align::Center);
    thumbnail.set_can_target(false);
    thumbnail.set_draw_func({
        let runtime = session.runtime.clone();
        move |widget, cr, width, height| {
            let surface = runtime
                .try_borrow()
                .ok()
                .and_then(|runtime| runtime.watermark_surface.clone());
            match surface {
                Some(surface) => paint_thumbnail_surface(cr, width, height, &surface),
                None => paint_empty_thumbnail(widget, cr, width, height),
            }
        }
    });
    let name_label = Label::new(Some(
        selected_name.as_deref().unwrap_or(&t("Select image...")),
    ));
    name_label.set_hexpand(true);
    name_label.set_xalign(0.0);
    name_label.set_valign(Align::Center);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    let folder = Image::from_icon_name(icon_names::shipped::FOLDER_OPEN_REGULAR);
    folder.set_pixel_size(13);
    folder.set_valign(Align::Center);
    picker_inner.append(&thumbnail);
    picker_inner.append(&name_label);
    picker_inner.append(&folder);
    picker.set_child(Some(&picker_inner));
    picker_row.append(&picker);

    let clear = Button::new();
    clear.set_has_frame(false);
    clear.add_css_class("editor-footer-icon-button");
    clear.set_size_request(28, 28);
    clear.set_valign(Align::Center);
    let clear_icon = Image::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
    clear_icon.set_pixel_size(14);
    clear.set_child(Some(&clear_icon));
    clear.set_tooltip_text(Some(&t("Remove the watermark image")));
    clear.set_sensitive(selected_name.is_some());
    clear.set_visible(selected_name.is_some());
    picker_row.append(&clear);
    body.append(&picker_row);

    // ── Text entry ──
    let text_row = GtkBox::new(Orientation::Horizontal, 6);
    text_row.add_css_class("editor-motion-content-field");
    text_row.set_size_request(-1, 34);
    text_row.set_valign(Align::Center);
    let text_glyph = text_glyph_icon();
    text_glyph.set_margin_start(9);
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
    let style_buttons: Rc<RefCell<Vec<(WatermarkStyle, ToggleButton)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let tile_areas: Rc<Vec<DrawingArea>> = Rc::new(
        STYLE_ORDER
            .iter()
            .enumerate()
            .map(|(index, style)| {
                let (button, area) = style_tile(*style, session.runtime.clone());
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
    position_field.set_size_request(-1, 54);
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
            let carousel_preview = carousel_preview.clone();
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
                carousel_preview.queue_draw();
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
            let carousel_preview = carousel_preview.clone();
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
                carousel_preview.queue_draw();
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
        let carousel_preview = carousel_preview.clone();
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
            carousel_preview.queue_draw();
            let (has_image, size, inset) = runtime
                .try_borrow()
                .map(|runtime| {
                    let watermark = canvas_settings(&runtime.motion.watermark);
                    (
                        watermark.image_file_name.is_some(),
                        watermark.size,
                        watermark.inset,
                    )
                })
                .unwrap_or((false, 0.0, 0.0));
            clear.set_visible(has_image);
            clear.set_sensitive(has_image);
            // New content moves the mark to the bottom-centre defaults; the
            // numeric fields and the pad have to follow that model change
            // without a panel rebuild.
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
            thumbnail.queue_draw();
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
        let carousel_preview = carousel_preview.clone();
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
            carousel_preview.queue_draw();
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
        let carousel_preview = carousel_preview.clone();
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
            carousel_preview.queue_draw();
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
        let carousel_preview = carousel_preview.clone();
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
            carousel_preview.queue_draw();
        }
    });
    pad.connect_position_chosen({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let carousel_preview = carousel_preview.clone();
        move |x, y| {
            let mut runtime = runtime.borrow_mut();
            if canvas_settings(&runtime.motion.watermark).position == (x, y) {
                return;
            }
            begin_watermark_edit(&mut runtime, false);
            runtime.motion.watermark.position = (x, y);
            drop(runtime);
            preview.queue_draw();
            carousel_preview.queue_draw();
        }
    });
    pad.connect_interaction_ended({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        move || end_live_preview(&runtime, &preview)
    });

    text_entry.connect_changed({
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

    enable.connect_active_notify({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let body = body.clone();
        move |enable| {
            let active = enable.is_active();
            let mut runtime = runtime.borrow_mut();
            if runtime.motion.watermark.enabled == active {
                return;
            }
            runtime.begin_motion_command();
            runtime.motion.watermark.enabled = active;
            drop(runtime);
            body.set_visible(active);
            preview.queue_draw();
        }
    });

    // The panel is built with the current mark, but the carousel arrows and
    // the Remove action derive their state from the runtime, so settle them
    // before the first frame.
    refresh_page();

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

fn paint_sample(
    cr: &Context,
    width: i32,
    height: i32,
    mark: &MotionWatermark,
    image: Option<&ImageSurface>,
) {
    let mut sample = mark.clone();
    sample.enabled = true;
    sample.canvas = true;
    sample.size = 0.8;
    sample.position = (0.5, 0.5);
    sample.inset = 0.0;
    paint_canvas_watermark(
        cr,
        MotionStage::output(f64::from(width.max(1)), f64::from(height.max(1))),
        &sample,
        image,
    );
}

/// Short stand-in for the style tiles. A nine-character placeholder would be
/// wider than the sample chip, so the tiles keep a compact word of their own.
fn style_sample_text() -> String {
    t("Shop")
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

fn droplet_icon() -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(18);
    area.set_content_height(18);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(|widget, cr, width, height| {
        let color = widget.color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            0.92,
        );
        let width = f64::from(width.max(1));
        let height = f64::from(height.max(1));
        let cx = width * 0.5;
        let cy = height * 0.62;
        let radius = height * 0.27;
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        cr.fill().ok();
        cr.move_to(cx, height * 0.1);
        cr.line_to(cx - radius * 0.78, cy - radius * 0.2);
        cr.line_to(cx + radius * 0.78, cy - radius * 0.2);
        cr.close_path();
        cr.fill().ok();
    });
    area
}

fn text_glyph_icon() -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(18);
    area.set_content_height(18);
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
        cr.set_line_width(1.4);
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
    button.set_size_request(28, 28);
    button.set_valign(Align::Center);
    let image = Image::from_icon_name(icon);
    image.set_pixel_size(14);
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
) -> (ToggleButton, DrawingArea) {
    let button = ToggleButton::new();
    button.set_has_frame(false);
    button.set_size_request(40, 32);
    button.add_css_class("editor-frame-style-tile");
    button.set_tooltip_text(Some(&t("Watermark style")));
    let area = DrawingArea::new();
    area.set_content_width(40);
    area.set_content_height(32);
    area.set_can_target(false);
    area.set_draw_func(move |_, cr, width, height| {
        let (dark, active) = runtime
            .try_borrow()
            .map(|runtime| {
                let watermark = &runtime.motion.watermark;
                (watermark.dark, watermark.style == style)
            })
            .unwrap_or((false, false));
        draw_style_tile_card(cr, width, height, active);
        let mut sample = MotionWatermark::default();
        sample.enabled = true;
        sample.canvas = true;
        sample.mode = WatermarkMode::Text;
        sample.style = style;
        sample.dark = dark;
        sample.text = style_sample_text();
        paint_sample(cr, width, height, &sample, None);
    });
    button.set_child(Some(&area));
    (button, area)
}

/// The blue mini card behind a style sample. It is local decoration for the
/// control, not a watermark surface, so it never reaches the renderer or an
/// export.
fn draw_style_tile_card(cr: &Context, width: i32, height: i32, active: bool) {
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    if active {
        crate::capture::editor::render::rounded_rect_path(
            cr,
            1.0,
            1.0,
            width - 2.0,
            height - 2.0,
            9.0,
        );
        cr.set_source_rgb(0.96, 0.42, 0.16);
        cr.set_line_width(2.0);
        cr.stroke().ok();
    }
    let x = 2.5;
    let y = 2.5;
    let w = (width - 5.0).max(1.0);
    let h = (height - 5.0).max(1.0);
    crate::capture::editor::render::rounded_rect_path(cr, x, y, w, h, 7.0);
    cr.set_source_rgb(0.16, 0.25, 0.62);
    cr.fill().ok();
    let _ = cr.save();
    crate::capture::editor::render::rounded_rect_path(cr, x, y, w, h, 7.0);
    cr.clip();
    cr.set_source_rgba(0.38, 0.56, 0.96, 0.55);
    cr.move_to(x - w * 0.1, y + h);
    cr.line_to(x + w * 0.5, y);
    cr.line_to(x + w * 0.86, y);
    cr.line_to(x + w * 0.26, y + h);
    cr.close_path();
    cr.fill().ok();
    cr.set_source_rgba(0.98, 0.62, 0.26, 0.85);
    cr.move_to(x, y + h * 0.76);
    cr.line_to(x + w * 0.31, y + h * 0.48);
    cr.line_to(x + w * 0.55, y + h * 0.7);
    cr.line_to(x + w * 0.74, y + h * 0.52);
    cr.line_to(x + w, y + h * 0.8);
    cr.line_to(x + w, y + h);
    cr.line_to(x, y + h);
    cr.close_path();
    cr.fill().ok();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.78);
    cr.arc(x + w * 0.74, y + h * 0.26, 2.8, 0.0, std::f64::consts::TAU);
    cr.fill().ok();
    let _ = cr.restore();
}

fn control_label(label: &str) -> Label {
    let label = Label::new(Some(&t(label)));
    label.add_css_class("editor-dimension-label");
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
    field.set_size_request(-1, 54);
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
    entry.add_controller(focus);

    let drag = GestureDrag::new();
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
        let step = (max_percent - min_percent) / 200.0;
        move |_, _dx, dy| commit(drag_start.get() - dy * step, true)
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
        let step = (max_percent - min_percent) / 100.0;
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
                if !entry.has_focus() {
                    entry.set_text(&format!("{:.0}", percent));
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

fn paint_empty_thumbnail(widget: &DrawingArea, cr: &Context, width: i32, height: i32) {
    let color = widget.color();
    let red = f64::from(color.red());
    let green = f64::from(color.green());
    let blue = f64::from(color.blue());
    let width = f64::from(width);
    let height = f64::from(height);
    crate::capture::editor::render::rounded_rect_path(cr, 0.0, 0.0, width, height, 7.0);
    cr.set_source_rgba(red, green, blue, 0.10);
    cr.fill().ok();
    crate::capture::editor::render::rounded_rect_path(
        cr,
        5.5,
        5.5,
        (width - 11.0).max(1.0),
        (height - 11.0).max(1.0),
        3.0,
    );
    cr.set_source_rgba(red, green, blue, 0.5);
    cr.set_line_width(1.2);
    cr.stroke().ok();
    cr.set_source_rgba(red, green, blue, 0.62);
    cr.arc(width * 0.68, height * 0.36, 1.7, 0.0, std::f64::consts::TAU);
    cr.fill().ok();
    cr.move_to(width * 0.2, height * 0.76);
    cr.line_to(width * 0.4, height * 0.5);
    cr.line_to(width * 0.55, height * 0.67);
    cr.line_to(width * 0.66, height * 0.56);
    cr.line_to(width * 0.8, height * 0.76);
    cr.close_path();
    cr.fill().ok();
}
