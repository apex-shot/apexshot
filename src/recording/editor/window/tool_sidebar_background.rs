// Background panel for the recording (video) editor.
//
// Accessed through the left tool rail next to Cursor; opens on the right
// just like the Cursor panel. The fill is picked from one of three sources —
// a bundled wallpaper, a hand-drawn custom fill, or an image from disk —
// above the Padding and Radius controls.
//
// Included into `tool_sidebar.rs`, so parent imports (gtk, state, FillSlider,
// color dots, `t`, ..) are already in scope; only truly new items are
// imported here.

use std::path::{Path, PathBuf};

use crate::capture::editor::window::icon_names;
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::VideoGradient;
use crate::recording::editor::window::custom_wallpaper_popover::bitmap_to_surface;

/// Short landscape wallpaper thumbnails and a fixed four-row viewport,
/// matching the image editor's Appearance sidebar so the two catalogs read
/// identically.
const WALLPAPER_THUMB_HEIGHT: i32 = 36;
const WALLPAPER_VISIBLE_ROWS: i32 = 4;
const WALLPAPER_PAGE_HEIGHT: i32 = WALLPAPER_VISIBLE_ROWS * (WALLPAPER_THUMB_HEIGHT + 4);

fn video_wallpaper_files() -> Vec<&'static str> {
    crate::capture::editor::window::background_panel::MOTION_WALLPAPER_FILES
        .iter()
        .copied()
        .filter(|name| name.starts_with("wallpaper-"))
        .collect()
}

fn wallpaper_full_path(file_name: &str) -> PathBuf {
    crate::capture::editor::window::background_panel::background_gradient_asset_path(file_name)
}

fn wallpaper_thumb_path(file_name: &str) -> PathBuf {
    crate::capture::editor::window::background_panel::motion_wallpaper_preview_asset_path(file_name)
}

fn wallpaper_file_name(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_owned())
}

struct BackgroundPanel {
    widget: GtkBox,
    refresh: Rc<dyn Fn()>,
}

/// Which source page the panel is showing. This is view state, deliberately
/// separate from the model's fill: picking the Wallpaper tab should reveal
/// the grid even when no wallpaper is selected yet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BgPage {
    Wallpaper,
    Custom,
    Image,
}

/// What the Custom row's chip is previewing. The fill decides: a flat color is
/// drawn as itself, a gradient is rasterized so its ramp shows, and an unset
/// fill leaves the chip empty.
enum FillPreview {
    Empty,
    Color((u8, u8, u8)),
    Gradient(VideoGradient),
}

fn build_background_panel(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) -> BackgroundPanel {
    use crate::capture::editor::window::background_sidebar::{
        attach_background_image_picker, build_background_library, build_background_section,
    };

    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.add_css_class("recording-editor-background-panel");
    panel.add_css_class("editor-motion-inspector");
    panel.add_css_class("editor-appearance-pages");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let body = GtkBox::new(Orientation::Vertical, 12);
    body.add_css_class("recording-editor-zoom-body");
    body.add_css_class("recording-editor-cursor-tab-body");
    body.set_hexpand(true);

    let cards = build_background_section();

    cards.none.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| {
            let changed = {
                let mut guard = state.lock().unwrap();
                if guard.background.is_none() {
                    false
                } else {
                    guard.background = VideoBackground::None;
                    true
                }
            };
            if changed {
                on_change();
            }
        }
    });

    // Color reuses the shared fill popover (Color and Gradient pages).
    crate::recording::editor::window::custom_wallpaper_popover::build_custom_fill_popover(
        &panel,
        &cards.color,
        &t("Color"),
        crate::recording::editor::window::custom_wallpaper_popover::FillOps::for_video(
            state.clone(),
        ),
        on_change.clone(),
    );

    // Image opens the shared chooser card: click to pick a file, or drop one
    // on it. There is no third-party image service row.
    let image_path_handler: Rc<dyn Fn(PathBuf)> = {
        let state = state.clone();
        let on_change = on_change.clone();
        Rc::new(move |path: PathBuf| {
            let supported = path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|extension| matches!(extension.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"))
                .unwrap_or(false);
            if !supported {
                return;
            }
            if state.lock().unwrap().background == VideoBackground::Wallpaper(path.clone()) {
                return;
            }
            state.lock().unwrap().background = VideoBackground::Wallpaper(path);
            on_change();
        })
    };
    attach_background_image_picker(
        &cards.image,
        &panel,
        &t("Custom Image"),
        image_path_handler,
    );

    let library = build_background_library(
        {
            let state = state.clone();
            Rc::new(move || {
                let guard = state.lock().unwrap();
                let VideoBackground::Wallpaper(path) = &guard.background else {
                    return None;
                };
                crate::capture::editor::window::background_panel::MOTION_WALLPAPER_FILES
                    .iter()
                    .find_map(|name| {
                        (crate::capture::editor::window::background_panel::background_gradient_asset_path(name) == *path)
                            .then(|| (*name).to_owned())
                    })
            })
        },
        {
            let state = state.clone();
            let on_change = on_change.clone();
            Rc::new(move |name: String| {
                let full = crate::capture::editor::window::background_panel::background_gradient_asset_path(&name);
                {
                    let mut guard = state.lock().unwrap();
                    if guard.background == VideoBackground::Wallpaper(full.clone()) {
                        return;
                    }
                    guard.background = VideoBackground::Wallpaper(full);
                }
                on_change();
            })
        },
    );

    // --- Padding and Radius: number pill + slider, per the mock. ---
    // Padding uses the image editor's reference-percent readout and range;
    // both editors store the same 400px-long-edge slider units.
    let padding_row = bg_value_row(&t("Padding"), |value| format!("{:.0}%", value / 4.0));
    padding_row.scale.set_range(0.0, 200.0);
    padding_row.scale.set_increments(2.0, 20.0);
    bind_bg_value(
        &padding_row,
        &Rc::new(Cell::new(false)),
        &state,
        &on_change,
        |guard, value| guard.background_padding = value,
    );

    // Radius follows padding's units: both are slider values against a 400px
    // long edge, so the number in the pill matches what export draws. The 0-40
    // ceiling matches the image editor's Border Radius slider, and the mask
    // uses the same squircle corner profile.
    let radius_row = bg_value_row(&t("Radius"), |value| format!("{value:.0}"));
    radius_row.scale.set_range(0.0, 40.0);
    radius_row.scale.set_increments(0.4, 4.0);
    bind_bg_value(
        &radius_row,
        &Rc::new(Cell::new(false)),
        &state,
        &on_change,
        |guard, value| guard.background_corner_radius = value,
    );

    let frame_section = sidebar_section(&t("Frame"));
    let options = GtkBox::new(Orientation::Vertical, 8);
    options.add_css_class("recording-editor-bg-options");
    options.set_hexpand(true);
    options.append(&padding_row.widget);
    options.append(&radius_row.widget);
    frame_section.body.append(&options);

    body.append(&library.root);
    body.append(&cards.root);
    body.append(&frame_section.root);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-zoom-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::External);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&body));
    // Open on the Background cards, not wherever focus last left the long
    // library; the adjustment is seated before the first frame paints.
    scroll.connect_map(|scroll| {
        let scroll = scroll.clone();
        glib::idle_add_local_once(move || scroll.vadjustment().set_value(0.0));
    });
    panel.append(&scroll);

    let refresh = {
        let state = state.clone();
        let cards = cards;
        let library = library;
        let padding_row_value = padding_row.clone();
        let radius_row_value = radius_row.clone();
        Rc::new(move || {
            let (background, padding, radius) = {
                let guard = state.lock().unwrap();
                (
                    guard.background.clone(),
                    guard.background_padding,
                    guard.background_corner_radius,
                )
            };
            let set_active = |button: &Button, active: bool| {
                if active {
                    button.add_css_class("active-background-option");
                } else {
                    button.remove_css_class("active-background-option");
                }
            };
            let has_background = !background.is_none();
            match &background {
                VideoBackground::Plain { r, g, b } => cards.sync_swatch(Some((*r, *g, *b)), None),
                VideoBackground::Gradient(gradient) => cards.sync_swatch(None, Some(gradient)),
                _ => cards.sync_swatch(None, None),
            }
            set_active(&cards.none, matches!(background, VideoBackground::None));
            set_active(
                &cards.color,
                matches!(
                    background,
                    VideoBackground::Plain { .. } | VideoBackground::Gradient(_)
                ),
            );
            set_active(&cards.image, matches!(background, VideoBackground::Wallpaper(_)));
            for row in [&padding_row_value, &radius_row_value] {
                row.widget.set_sensitive(has_background);
                row.widget.set_opacity(if has_background { 1.0 } else { 0.45 });
            }
            padding_row_value.sync_value(padding);
            radius_row_value.sync_value(radius);
            (library.refresh)();
        }) as Rc<dyn Fn()>
    };

    (refresh)();

    BackgroundPanel {
        widget: panel,
        refresh,
    }
}

fn bg_tab_button(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(label);
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    if let Some(child) = button.child().and_downcast::<Label>() {
        child.set_max_width_chars(7);
        child.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    button
}

fn wallpaper_file_name_from_background(background: &VideoBackground) -> Option<String> {
    match background {
        VideoBackground::Wallpaper(path) => wallpaper_file_name(path),
        _ => None,
    }
}

/// Paint a real gradient into the Custom row's chip.
///
/// The raster comes from the same renderer the live preview and the exported
/// still use, so stop positions, kind, angle, reversal and alpha all agree with
/// what the user set — a Cairo gradient here would be a second description of
/// the same fill and could drift. Half resolution is finer than a 28px chip can
/// show and keeps a redraw on every drag step cheap, matching the stop bar in
/// the Custom Wallpaper popover.
pub(crate) fn draw_gradient_chip(
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    gradient: &VideoGradient,
    radius: f64,
) {
    // The chip's frame is inset by the hairline below, exactly as the flat
    // color chip's is, so both fills sit in the same box.
    let w = (width - 1.0).max(1.0);
    let h = (height - 1.0).max(1.0);
    let bitmap = render_gradient(
        gradient,
        ((w * 0.5).round() as u32).max(1),
        ((h * 0.5).round() as u32).max(1),
    );
    let surface = bitmap_to_surface(&bitmap);
    let _ = cr.save();
    fill_slider_rounded_rect(cr, 0.5, 0.5, w, h, radius);
    cr.clip();
    cr.translate(0.5, 0.5);
    // Scale the half-resolution raster back up over the chip's box.
    cr.scale(w / bitmap.width as f64, h / bitmap.height as f64);
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();

    fill_slider_rounded_rect(cr, 0.5, 0.5, w, h, radius);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.28);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();
}

/// A labelled slider row. The filled slider draws its own name and value,
/// so the row is just the track — no separate number field to keep in sync.
#[derive(Clone)]
struct BgValueRow {
    widget: GtkBox,
    scale: FillSlider,
    syncing: Rc<Cell<bool>>,
}

fn bg_value_row(
    label: &str,
    format: impl Fn(f64) -> String + 'static,
) -> BgValueRow {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.add_css_class("recording-editor-bg-value-row");
    row.set_hexpand(true);

    let scale = FillSlider::new_with_value_text(label, move |value, _, _| format(value));
    let track = scale.widget();
    track.set_hexpand(true);
    track.set_size_request(-1,ui_px(32.0));
    row.append(&track);

    BgValueRow {
        widget: row,
        scale,
        syncing: Rc::new(Cell::new(false)),
    }
}

impl BgValueRow {
    /// Push state into the widget without re-entering the write path.
    fn sync_value(&self, value: f64) {
        self.syncing.set(true);
        self.scale.set_value(value);
        self.syncing.set(false);
    }
}

/// Wire a row's slider to one state field.
fn bind_bg_value(
    row: &BgValueRow,
    syncing: &Rc<Cell<bool>>,
    state: &Arc<Mutex<VideoEditState>>,
    on_change: &Rc<dyn Fn()>,
    write: impl Fn(&mut VideoEditState, f64) + Clone + 'static,
) {
    let scale_row = row.clone();
    let scale_state = state.clone();
    let scale_change = on_change.clone();
    let scale_syncing = syncing.clone();
    let slider_write = write;
    row.scale.connect_value_changed(move |slider| {
        if scale_syncing.get() || scale_row.syncing.get() {
            return;
        }
        slider_write(&mut scale_state.lock().unwrap(), slider.value());
        scale_change();
    });
}

/// The one background-image chooser the panel may have up at a time.
#[derive(Clone, Default)]
struct OpenBackgroundImageChooser(Rc<RefCell<OpenBackgroundImageChooserState>>);

#[derive(Default)]
struct OpenBackgroundImageChooserState {
    active: bool,
    chooser: Option<gtk4::FileChooserNative>,
}

impl OpenBackgroundImageChooser {
    fn claim(&self) -> bool {
        let mut state = self.0.borrow_mut();
        if state.active {
            return false;
        }
        state.active = true;
        true
    }

    fn retain(&self, chooser: &gtk4::FileChooserNative) {
        self.0.borrow_mut().chooser = Some(chooser.clone());
    }

    fn release(&self) {
        let mut state = self.0.borrow_mut();
        state.active = false;
        state.chooser.take();
    }
}

/// Pick any image from disk to sit behind the video.
fn pick_background_image(
    widget: &impl IsA<Widget>,
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
    open_image_chooser: OpenBackgroundImageChooser,
) {
    if !open_image_chooser.claim() {
        return;
    }
    let Some(chooser) = pick_image_chooser(widget) else {
        open_image_chooser.release();
        return;
    };
    let chooser_slot = Rc::downgrade(&open_image_chooser.0);
    let on_change = Rc::downgrade(&on_change);
    chooser.connect_response(move |dialog, response| {
        let selected_path = (response == gtk4::ResponseType::Accept)
            .then(|| dialog.file().and_then(|file| file.path()))
            .flatten();
        dialog.hide();
        let Some(chooser_slot) = chooser_slot.upgrade() else {
            return;
        };
        OpenBackgroundImageChooser(chooser_slot).release();
        let Some(path) = selected_path else {
            return;
        };
        state.lock().unwrap().background = VideoBackground::Wallpaper(path);
        if let Some(on_change) = on_change.upgrade() {
            on_change();
        }
    });
    open_image_chooser.retain(&chooser);
    chooser.show();
}

fn pick_image_chooser(widget: &impl IsA<Widget>) -> Option<gtk4::FileChooserNative> {
    let root = widget.root()?;
    let window = root.downcast::<Window>().ok();
    let cancel = t("Cancel");
    let chooser = gtk4::FileChooserNative::new(
        Some(&t("Select background image")),
        window.as_ref(),
        gtk4::FileChooserAction::Open,
        Some(&t("Select")),
        Some(&cancel),
    );
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some(&t("Images")));
    for mime in ["image/png", "image/jpeg", "image/webp"] {
        filter.add_mime_type(mime);
    }
    for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
        filter.add_pattern(pattern);
    }
    chooser.add_filter(&filter);
    Some(chooser)
}


// Small bundled thumbs decode fast; a missing thumb leaves the tile empty
// rather than decoding a multi-megapixel wallpaper on the UI thread.
fn decode_wallpaper_thumb(path: &Path) -> Option<gtk4::cairo::ImageSurface> {
    let image = image::open(path).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let stride = gtk4::cairo::Format::ARgb32.stride_for_width(width).ok()?;
    // Premultiplied ARgb32 bytes, matching the image editor's conversion.
    let data: Vec<u8> = image
        .pixels()
        .flat_map(|pixel| {
            let [r, g, b, a] = pixel.0;
            let a = a as u32;
            let pr = ((r as u32 * a + 127) / 255) as u8;
            let pg = ((g as u32 * a + 127) / 255) as u8;
            let pb = ((b as u32 * a + 127) / 255) as u8;
            [pb, pg, pr, a as u8]
        })
        .collect();
    gtk4::cairo::ImageSurface::create_for_data(
        data,
        gtk4::cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .ok()
}

// Cover-fit paint with the same rounded corners as the image editor tiles.
fn paint_wallpaper_thumb(
    cr: &gtk4::cairo::Context,
    surface: &gtk4::cairo::ImageSurface,
    width: i32,
    height: i32,
) {
    let source_w = surface.width().max(1) as f64;
    let source_h = surface.height().max(1) as f64;
    let scale = (width as f64 / source_w).max(height as f64 / source_h);
    let _ = cr.save();
    wallpaper_thumb_rounded_rect(cr, 0.0, 0.0, width as f64, height as f64, 4.0);
    cr.clip();
    cr.translate(
        (width as f64 - source_w * scale) * 0.5,
        (height as f64 - source_h * scale) * 0.5,
    );
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn wallpaper_thumb_rounded_rect(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}
