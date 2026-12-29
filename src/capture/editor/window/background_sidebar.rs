//! Shared sidebar chrome for the Background picker and its bundled library.
//!
//! Both editors route their background source through the same three choice
//! cards (None / Color / Image), the same image chooser popover, and the same
//! wallpaper grid. The editors keep ownership of what a pick writes to; this
//! module only builds the widgets and reports picks through closures.

use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::cairo::ImageSurface;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{
    glib, Align, Box as GtkBox, Button, DrawingArea, DropTarget, FileChooserAction,
    FileChooserNative, FileFilter, Grid, Label, Orientation, Popover, Window,
};

use crate::capture::editor::ui_support::{ui_px, ui_px_f, ui_px_i};
use crate::capture::editor::window::background_panel::{
    motion_wallpaper_preview_asset_path, MOTION_WALLPAPER_FILES,
};
use crate::i18n::t;
use crate::recording::editor::model::{VideoBackground, VideoGradient};
use crate::recording::editor::window::tool_sidebar::draw_gradient_chip;

/// The three Background source cards.
#[derive(Clone)]
pub(crate) struct BackgroundSection {
    pub(crate) root: GtkBox,
    pub(crate) none: Button,
    pub(crate) color: Button,
    pub(crate) image: Button,
    swatch: Rc<RefCell<VideoBackground>>,
    preview: DrawingArea,
}

impl BackgroundSection {
    /// Keep the swatch in sync with edits and undo without copying a gradient on every tick.
    pub(crate) fn sync_swatch(
        &self,
        color: Option<(u8, u8, u8)>,
        gradient: Option<&VideoGradient>,
    ) {
        let mut current = self.swatch.borrow_mut();
        if let Some(gradient) = gradient {
            if matches!(&*current, VideoBackground::Gradient(old) if old == gradient) {
                return;
            }
            *current = VideoBackground::Gradient(gradient.clone());
        } else {
            let next = match color {
                Some((r, g, b)) => VideoBackground::Plain { r, g, b },
                None => VideoBackground::None,
            };
            if *current == next {
                return;
            }
            *current = next;
        }
        self.preview.queue_draw();
    }
}

/// Build the shared Background heading and its None / Color / Image cards.
pub(crate) fn build_background_section() -> BackgroundSection {
    let root = GtkBox::new(Orientation::Vertical, 8);
    root.add_css_class("editor-bg-redesign");
    root.set_hexpand(true);

    let header = GtkBox::new(Orientation::Horizontal, 8);
    header.add_css_class("editor-bg-header");
    header.set_hexpand(true);
    let title = Label::new(Some(&t("Background")));
    title.add_css_class("editor-bg-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);
    root.append(&header);

    let choices = GtkBox::new(Orientation::Horizontal, 6);
    choices.add_css_class("editor-bg-choices");
    choices.set_homogeneous(true);
    choices.set_hexpand(true);
    let swatch = Rc::new(RefCell::new(VideoBackground::None));
    let preview = DrawingArea::new();
    preview.set_content_width(ui_px(27.0));
    preview.set_content_height(ui_px(27.0));
    preview.set_halign(Align::Center);
    preview.set_valign(Align::Center);
    preview.set_can_target(false);
    preview.set_draw_func({
        let swatch = swatch.clone();
        move |area, cr, width, height| {
            let (w, h) = (f64::from(width), f64::from(height));
            let radius = w.min(h) / 2.0 - 0.5;
            match &*swatch.borrow() {
                VideoBackground::Plain { r, g, b } => {
                    cr.arc(w / 2.0, h / 2.0, radius, 0.0, TAU);
                    cr.set_source_rgb(
                        f64::from(*r) / 255.0,
                        f64::from(*g) / 255.0,
                        f64::from(*b) / 255.0,
                    );
                    let _ = cr.fill_preserve();
                    cr.set_source_rgba(0.5, 0.5, 0.5, 0.5);
                    cr.set_line_width(1.0);
                    let _ = cr.stroke();
                }
                VideoBackground::Gradient(gradient) => {
                    draw_gradient_chip(cr, w, h, gradient, radius)
                }
                _ => {
                    let ink = area.color();
                    cr.set_source_rgba(
                        ink.red().into(),
                        ink.green().into(),
                        ink.blue().into(),
                        ink.alpha().into(),
                    );
                    cr.translate(w / 2.0, h / 2.0);
                    cr.scale(w / 24.0, h / 24.0);
                    cr.rotate(std::f64::consts::FRAC_PI_4);
                    rounded_rect(cr, -2.9, -11.0, 5.8, 9.5, 2.9);
                    rounded_rect(cr, -4.7, -4.0, 9.4, 2.4, 1.2);
                    let _ = cr.fill();
                    cr.set_line_width(1.8);
                    cr.move_to(-1.8, -2.0);
                    cr.line_to(-1.8, 7.0);
                    cr.line_to(0.0, 10.0);
                    cr.line_to(1.8, 7.0);
                    cr.line_to(1.8, -2.0);
                    let _ = cr.stroke();
                }
            }
        }
    });
    let (none, none_wrap) =
        background_choice("None", &choice_icon(BackgroundChoiceGlyph::None, 28.0));
    let (color, color_wrap) = background_choice("Color", &preview);
    let (image, image_wrap) =
        background_choice("Image", &choice_icon(BackgroundChoiceGlyph::Image, 28.0));
    choices.append(&none_wrap);
    choices.append(&color_wrap);
    choices.append(&image_wrap);
    root.append(&choices);

    BackgroundSection {
        root,
        none,
        color,
        image,
        swatch,
        preview,
    }
}

fn background_choice(label: &str, icon: &DrawingArea) -> (Button, GtkBox) {
    let name = t(label);
    let button = Button::new();
    button.add_css_class("editor-bg-choice");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    button.set_child(Some(icon));

    let wrap = GtkBox::new(Orientation::Vertical, 6);
    wrap.add_css_class("editor-bg-choice-wrap");
    wrap.set_hexpand(true);
    wrap.set_halign(Align::Fill);
    let text = Label::new(Some(&name));
    text.add_css_class("editor-bg-choice-label");
    text.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    text.set_tooltip_text(Some(&name));
    text.set_xalign(0.5);
    wrap.append(&button);
    wrap.append(&text);
    (button, wrap)
}

#[derive(Clone, Copy)]
enum BackgroundChoiceGlyph {
    None,
    Image,
    Add,
}

fn choice_icon(glyph: BackgroundChoiceGlyph, size: f64) -> DrawingArea {
    let icon = DrawingArea::new();
    icon.add_css_class("editor-bg-choice-glyph");
    icon.set_content_width(ui_px(size));
    icon.set_content_height(ui_px(size));
    icon.set_halign(Align::Center);
    icon.set_valign(Align::Center);
    icon.set_can_target(false);
    icon.set_draw_func(move |area, cr, width, height| {
        let scale = f64::from(width.min(height)) / 24.0;
        cr.translate(f64::from(width) / 2.0, f64::from(height) / 2.0);
        cr.scale(scale, scale);
        let color = area.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
        match glyph {
            BackgroundChoiceGlyph::None => {
                rounded_rect(cr, -10.0, -10.0, 20.0, 20.0, 4.0);
                cr.set_line_width(1.0);
                let _ = cr.stroke_preserve();
                cr.clip();
                for row in 0..4 {
                    for col in (row % 2..4).step_by(2) {
                        cr.rectangle(f64::from(col * 5 - 10), f64::from(row * 5 - 10), 5.0, 5.0);
                    }
                }
            }
            BackgroundChoiceGlyph::Image => {
                rounded_rect(cr, -9.0, -9.0, 18.0, 18.0, 4.5);
                cr.new_sub_path();
                cr.arc(-3.0, -3.0, 2.1, 0.0, TAU);
                cr.move_to(-6.5, 4.0);
                cr.curve_to(-3.0, -2.0, -2.5, 5.0, 1.0, 0.5);
                cr.curve_to(3.0, -2.0, 5.0, 0.0, 6.5, 2.0);
                cr.line_to(6.5, 4.0);
                cr.curve_to(6.5, 6.0, 5.5, 6.5, 4.0, 6.5);
                cr.line_to(-4.0, 6.5);
                cr.curve_to(-5.5, 6.5, -6.5, 6.0, -6.5, 4.0);
            }
            BackgroundChoiceGlyph::Add => {
                cr.arc(0.0, 0.0, 11.0, 0.0, TAU);
                let _ = cr.fill();
                cr.set_operator(gtk4::cairo::Operator::Clear);
                cr.set_fill_rule(gtk4::cairo::FillRule::Winding);
                rounded_rect(cr, -6.0, -1.0, 12.0, 2.0, 1.0);
                rounded_rect(cr, -1.0, -6.0, 2.0, 12.0, 1.0);
            }
        }
        let _ = cr.fill();
    });
    icon
}

/// GTK constrains native popups to the monitor, not to their editor window.
/// Seat the top edge explicitly, using the same coordinates as the sidebar.
pub(crate) fn place_background_popover(
    popover: &Popover,
    sidebar: &GtkBox,
    right: i32,
    anchor_y: i32,
) {
    let Some(window) = sidebar.root().and_downcast::<Window>() else {
        return;
    };
    let Some(bounds) = window.compute_bounds(sidebar) else {
        return;
    };
    let Some(body) = popover.child() else {
        return;
    };
    let (_, width, _, _) = body.measure(Orientation::Horizontal, -1);
    let (_, height, _, _) = body.measure(Orientation::Vertical, width);
    let gap = ui_px(10.0);
    let top = bounds.y().ceil() as i32 + gap;
    let bottom = (bounds.y() + bounds.height()).floor() as i32 - gap;
    let left = bounds.x().ceil() as i32 + gap;
    let end = (bounds.x() + bounds.width()).floor() as i32 - gap;
    let y = anchor_y.clamp(top, (bottom - height).max(top));
    let x = if right + width <= end {
        right
    } else {
        (-gap - width).clamp(left, (end - width).max(left))
    };
    popover.set_valign(Align::Start);
    popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x - 1, y, 1, 1)));
}

/// Attach the Custom Image chooser popover to its card. Clicking the
/// drop area opens a native file chooser; dropping a file on it takes the same
/// path. There is deliberately no third-party image service button.
pub(crate) fn attach_background_image_picker(
    anchor: &Button,
    sidebar: &GtkBox,
    title: &str,
    on_path: Rc<dyn Fn(PathBuf)>,
) -> Popover {
    let popover = Popover::new();
    popover.add_css_class("recording-editor-custom-popover");
    popover.add_css_class("editor-bg-media-popover");
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Right);
    popover.set_parent(sidebar);

    let body = GtkBox::new(Orientation::Vertical, 0);
    body.add_css_class("recording-editor-custom-body");
    body.add_css_class("editor-bg-media-body");
    let heading = Label::new(Some(title));
    heading.add_css_class("editor-bg-detail-title");
    heading.set_xalign(0.0);
    body.append(&heading);

    let drop = Button::new();
    drop.add_css_class("editor-bg-media-drop");
    drop.set_has_frame(false);
    drop.set_hexpand(true);
    let drop_cell = GtkBox::new(Orientation::Vertical, 7);
    drop_cell.set_halign(Align::Center);
    drop_cell.set_valign(Align::Center);
    drop_cell.set_hexpand(true);
    let drop_icon = choice_icon(BackgroundChoiceGlyph::Add, 22.0);
    let choose = Label::new(Some(&t("Choose image")));
    choose.add_css_class("editor-bg-media-drop-title");
    let hint = Label::new(Some(&t("Or drop it here")));
    hint.add_css_class("editor-bg-media-drop-hint");
    drop_cell.append(&drop_icon);
    drop_cell.append(&choose);
    drop_cell.append(&hint);
    drop.set_child(Some(&drop_cell));
    body.append(&drop);
    popover.set_child(Some(&body));

    let chooser_slot: Rc<RefCell<Option<FileChooserNative>>> = Rc::new(RefCell::new(None));
    drop.connect_clicked({
        let popover = popover.clone();
        let chooser_slot = chooser_slot.clone();
        let on_path = on_path.clone();
        move |button| {
            if chooser_slot.borrow().is_some() {
                return;
            }
            let Some(root) = button.root() else {
                return;
            };
            let window = root.downcast::<Window>().ok();
            let chooser = FileChooserNative::new(
                Some(&t("Custom Image")),
                window.as_ref(),
                FileChooserAction::Open,
                Some(&t("Choose")),
                Some(&t("Cancel")),
            );
            let filter = FileFilter::new();
            filter.set_name(Some(&t("Images")));
            for mime in ["image/png", "image/jpeg", "image/webp"] {
                filter.add_mime_type(mime);
            }
            for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
                filter.add_pattern(pattern);
            }
            chooser.add_filter(&filter);
            let slot = chooser_slot.clone();
            let on_path = on_path.clone();
            let popover = popover.clone();
            chooser.connect_response(move |dialog, response| {
                let path = (response == gtk4::ResponseType::Accept)
                    .then(|| dialog.file().and_then(|file| file.path()))
                    .flatten();
                dialog.hide();
                slot.borrow_mut().take();
                if let Some(path) = path {
                    popover.popdown();
                    on_path(path);
                }
            });
            *chooser_slot.borrow_mut() = Some(chooser.clone());
            chooser.show();
        }
    });

    let target = DropTarget::new(gio::File::static_type(), gtk4::gdk::DragAction::COPY);
    {
        let popover = popover.clone();
        let on_path = on_path.clone();
        target.connect_drop(move |_, value, _, _| {
            let Ok(file) = value.get::<gio::File>() else {
                return false;
            };
            let Some(path) = file.path() else {
                return false;
            };
            popover.popdown();
            on_path(path);
            true
        });
    }
    drop.add_controller(target);

    anchor.connect_clicked({
        let popover = popover.clone();
        let sidebar = sidebar.clone();
        let anchor = anchor.clone();
        move |_| {
            if let Some(bounds) = anchor.compute_bounds(&sidebar) {
                let x = std::iter::successors(sidebar.parent(), |widget| widget.parent())
                    .find(|widget| widget.has_css_class("editor-left-inspector"))
                    .and_then(|panel| panel.compute_bounds(&sidebar))
                    .map(|rect| (rect.x() + rect.width()).ceil() as i32 + 8)
                    .unwrap_or_else(|| sidebar.width() + 8);
                place_background_popover(&popover, &sidebar, x, bounds.y() as i32);
            }
            popover.popup();
        }
    });
    popover
}

/// Four rows of previews with the final slot reserved for the stack.
pub(crate) struct BackgroundLibrary {
    pub(crate) root: GtkBox,
    pub(crate) refresh: Rc<dyn Fn()>,
}

/// All library cards share one landscape thumbnail size, matching the
/// reference's 52x41 cells (the sidebar is the same fixed width in both
/// editors).
const LIBRARY_TILE_HEIGHT: i32 = 42;
const STACK_SLOT: usize = 4 * 4 - 1;

pub(crate) fn build_background_library(
    selected: Rc<dyn Fn() -> Option<String>>,
    on_pick: Rc<dyn Fn(String)>,
) -> BackgroundLibrary {
    let root = GtkBox::new(Orientation::Vertical, 8);
    root.add_css_class("editor-bg-library");
    root.set_hexpand(true);
    let heading = Label::new(Some(&t("Wallpapers")));
    heading.add_css_class("editor-bg-title");
    heading.set_xalign(0.0);
    root.append(&heading);

    let grid = Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(6);
    grid.set_row_spacing(6);
    grid.set_hexpand(true);
    root.append(&grid);
    let mut tiles = Vec::with_capacity(MOTION_WALLPAPER_FILES.len());
    let mut previews = Vec::with_capacity(MOTION_WALLPAPER_FILES.len());
    for (index, &file_name) in MOTION_WALLPAPER_FILES.iter().enumerate() {
        let (button, preview) = library_tile(file_name, &on_pick);
        previews.push(preview);
        if index < STACK_SLOT {
            attach_tile(&grid, &button, index);
        }
        tiles.push((file_name, button));
    }
    let tiles = Rc::new(tiles);

    let stack = gtk4::ToggleButton::new();
    stack.add_css_class("editor-bg-library-tile");
    stack.add_css_class("editor-bg-library-stack");
    stack.set_has_frame(false);
    stack.set_tooltip_text(Some(&t("Show more")));
    let icon = DrawingArea::new();
    icon.set_content_height(ui_px_i(LIBRARY_TILE_HEIGHT));
    icon.set_hexpand(true);
    let covers = [0, 1, 2].map(|i| previews[STACK_SLOT + i].surface.clone());
    // Video playback keeps the main loop busy. Do not gate loading on idle
    // time or on individual tiles being mapped after expanding the grid.
    root.connect_map({
        let pending = RefCell::new(Some(previews));
        let icon = icon.downgrade();
        move |_| {
            if let Some(previews) = pending.take() {
                glib::MainContext::default().spawn_local(load_library(previews, icon.clone()));
            }
        }
    });
    icon.set_draw_func({
        let stack = stack.downgrade();
        move |area, cr, width, height| {
            let expanded = stack.upgrade().is_some_and(|stack| stack.is_active());
            let images = covers.each_ref().map(|cover| cover.get().cloned());
            paint_stack_glyph(area, cr, width, height, expanded, &images);
        }
    });
    stack.set_child(Some(&icon));
    attach_tile(&grid, &stack, STACK_SLOT);
    stack.connect_toggled({
        let grid = grid.downgrade();
        let tiles = tiles.clone();
        move |stack| {
            let Some(grid) = grid.upgrade() else { return };
            let expanded = stack.is_active();
            grid.remove(stack);
            for (index, (_, button)) in tiles.iter().enumerate().skip(STACK_SLOT) {
                if expanded {
                    attach_tile(&grid, button, index);
                } else {
                    grid.remove(button);
                }
            }
            attach_tile(
                &grid,
                stack,
                if expanded { tiles.len() } else { STACK_SLOT },
            );
            stack.set_tooltip_text(Some(&t(if expanded { "Show less" } else { "Show more" })));
            icon.queue_draw();
        }
    });

    let last_selected = RefCell::new(None);
    let refresh: Rc<dyn Fn()> = {
        Rc::new(move || {
            let current = selected();
            if *last_selected.borrow() == current {
                return;
            }
            for &(file_name, ref button) in tiles.iter() {
                if current.as_deref() == Some(file_name) {
                    button.add_css_class("active-background-option");
                } else {
                    button.remove_css_class("active-background-option");
                }
            }
            *last_selected.borrow_mut() = current;
        })
    };
    refresh();
    BackgroundLibrary { root, refresh }
}

fn attach_tile(grid: &Grid, tile: &impl IsA<gtk4::Widget>, index: usize) {
    grid.attach(tile, (index % 4) as i32, (index / 4) as i32, 1, 1);
}

struct LibraryPreview {
    area: glib::WeakRef<DrawingArea>,
    surface: Rc<std::cell::OnceCell<ImageSurface>>,
}

fn library_tile(file_name: &str, on_pick: &Rc<dyn Fn(String)>) -> (Button, LibraryPreview) {
    let button = Button::new();
    button.add_css_class("editor-bg-library-tile");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(file_name));
    button.update_property(&[gtk4::accessible::Property::Label(file_name)]);
    let name = file_name.to_owned();
    button.set_size_request(-1, ui_px_i(LIBRARY_TILE_HEIGHT));
    let area = DrawingArea::new();
    area.set_content_height(ui_px_i(LIBRARY_TILE_HEIGHT));
    area.set_hexpand(true);
    let preview = LibraryPreview {
        area: area.downgrade(),
        surface: Rc::new(std::cell::OnceCell::new()),
    };
    area.set_draw_func({
        let surface = preview.surface.clone();
        move |area, cr, width, height| {
            if let Some(surface) = surface.get() {
                paint_library_thumb(cr, surface, width, height, 8.0);
            } else {
                paint_library_placeholder(area, cr, width, height);
            }
        }
    });
    button.set_child(Some(&area));
    button.connect_clicked({
        let on_pick = on_pick.clone();
        let name = name.clone();
        move |_| on_pick(name.clone())
    });
    (button, preview)
}

fn paint_library_placeholder(
    area: &DrawingArea,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let ink = area.color();
    rounded_rect_path(cr, 0.0, 0.0, f64::from(width), f64::from(height), 8.0);
    cr.set_source_rgba(
        ink.red().into(),
        ink.green().into(),
        ink.blue().into(),
        0.07,
    );
    let _ = cr.fill();
}

fn paint_library_thumb(
    cr: &gtk4::cairo::Context,
    surface: &ImageSurface,
    width: i32,
    height: i32,
    radius: f64,
) {
    let source_w = f64::from(surface.width()).max(1.0);
    let source_h = f64::from(surface.height()).max(1.0);
    let w = f64::from(width).max(1.0);
    let h = f64::from(height).max(1.0);
    let scale = (w / source_w).max(h / source_h);
    let _ = cr.save();
    rounded_rect_path(cr, 0.0, 0.0, w, h, radius);
    cr.clip();
    cr.translate((w - source_w * scale) * 0.5, (h - source_h * scale) * 0.5);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

// Decode one group at a time, visible rows first. Only plain pixel buffers
// cross threads; the main context wraps them in Cairo surfaces without copying.
async fn load_library(previews: Vec<LibraryPreview>, stack: glib::WeakRef<DrawingArea>) {
    const BATCH: usize = 8;
    for (batch, slots) in previews.chunks(BATCH).enumerate() {
        if stack.upgrade().is_none() {
            return;
        }
        let start = batch * BATCH;
        let names = &MOTION_WALLPAPER_FILES[start..start + slots.len()];
        let Ok(images) = gio::spawn_blocking(move || {
            names
                .iter()
                .map(|name| decode_library_thumb(name))
                .collect::<Vec<_>>()
        })
        .await
        else {
            continue;
        };
        for (slot, image) in slots.iter().zip(images) {
            let (Some(area), Some((w, h, bytes))) = (slot.area.upgrade(), image) else {
                continue;
            };
            if let Ok(surface) =
                ImageSurface::create_for_data(bytes, gtk4::cairo::Format::ARgb32, w, h, w * 4)
            {
                let _ = slot.surface.set(surface);
                area.queue_draw();
            }
        }
        if start <= STACK_SLOT + 2 && start + slots.len() > STACK_SLOT {
            if let Some(icon) = stack.upgrade() {
                icon.queue_draw();
            }
        }
    }
}

fn decode_library_thumb(name: &str) -> Option<(i32, i32, Vec<u8>)> {
    use super::background_panel::{background_gradient_asset_path, load_background_preview_image};
    let mut image = image::open(motion_wallpaper_preview_asset_path(name))
        .ok()
        .map(image::DynamicImage::into_rgba8)
        .or_else(|| load_background_preview_image(&background_gradient_asset_path(name), 200))?;
    let (w, h) = image.dimensions();
    // All catalog images are opaque JPEGs. Cairo stores ARGB in native order.
    for pixel in image.pixels_mut() {
        let [r, g, b, _] = pixel.0;
        pixel.0 = u32::from_be_bytes([255, r, g, b]).to_ne_bytes();
    }
    Some((w as i32, h as i32, image.into_raw()))
}

#[test]
fn expanded_library_decodes_every_bundled_preview() {
    for name in MOTION_WALLPAPER_FILES {
        let (w, h, bytes) = decode_library_thumb(name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(w > 0 && h > 0 && w <= 256 && h <= 256, "{name}");
        assert_eq!(bytes.len(), (w * h * 4) as usize, "{name}");
    }
}

fn paint_stack_glyph(
    area: &DrawingArea,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    expanded: bool,
    covers: &[Option<ImageSurface>; 3],
) {
    let (w, h) = (f64::from(width), f64::from(height));
    if !expanded {
        for (index, surface) in covers.iter().enumerate() {
            let _ = cr.save();
            cr.translate(w * 0.5, h * 0.5);
            cr.rotate([0.14, -0.10, 0.0][index]);
            cr.scale(0.85, 0.82);
            cr.translate(-w * 0.5, -h * 0.5);
            if let Some(surface) = surface {
                paint_library_thumb(cr, surface, width, height, 9.0);
            } else {
                paint_library_placeholder(area, cr, width, height);
            }
            rounded_rect(cr, 0.0, 0.0, w, h, 9.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.36);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            let _ = cr.restore();
        }
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    } else {
        let ink = area.color();
        cr.set_source_rgba(
            ink.red().into(),
            ink.green().into(),
            ink.blue().into(),
            ink.alpha().into(),
        );
    }
    cr.set_line_width(ui_px_f(1.8));
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    let cx = w / 2.0;
    let cy = h / 2.0;
    if expanded {
        cr.move_to(cx - 6.0, cy + 3.0);
        cr.line_to(cx, cy - 3.0);
        cr.line_to(cx + 6.0, cy + 3.0);
    } else {
        cr.move_to(cx - 6.0, cy - 3.0);
        cr.line_to(cx, cy + 3.0);
        cr.line_to(cx + 6.0, cy - 3.0);
    }
    let _ = cr.stroke();
}

fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let r = radius.min(width / 2.0).min(height / 2.0);
    cr.new_sub_path();
    cr.arc(x + width - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + width - r, y + height - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + height - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn rounded_rect_path(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    rounded_rect(cr, x, y, width, height, radius);
}
