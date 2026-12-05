// Mode cards for the video editor's redaction panel.
//
// Each card is a real render rather than an illustration. The sample is
// painted into a Cairo image surface at the tile's pixel size times the
// display scale, using pango and the app's UI font for every word, then run
// through the image editor's own pixelation (`apply_censor_rect`) and, for
// the portrait, its blur. The finished surface is cached per
// (theme, size, scale), so a repaint only blits it.
//
// The tile is the picture: the sample runs edge to edge and is clipped by
// the tile's rounded corners. No border, plate or padding sits around it.
// Subjects are zoomed in and cropped by the tile bounds, and the caption
// lives below the tile, outside it. The only chrome drawn over a sample is
// the hover wash, the selected card's accent ring, the keyboard focus ring
// and the busy line.

use crate::capture::editor::render::{
    apply_censor_rect, apply_hybrid_blur, cairo_argb_to_rgba_image, rgba_image_to_surface,
};
use crate::capture::editor::types::Rect as CensorRect;
use crate::i18n::t;
use gtk4::{
    cairo, glib, prelude::*, Align, Box as GtkBox, Button, DrawingArea, Grid, Label, Orientation,
    Widget,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The tile's logical height. The width comes from the grid, which gives the
/// tile its ~1.25:1 proportion at the sidebar's fixed width.
const SAMPLE_HEIGHT: i32 = 101;

const TAU: f64 = std::f64::consts::TAU;

const CARD_ACTIVE_CLASS: &str = "recording-editor-redaction-card-active";

/// #ff670d, the editor's single accent. The selected ring, the mask outline
/// and the busy line all use it.
const ACCENT: [f64; 4] = [1.0, 0.404, 0.051, 0.95];

/// The tile corner radius, shared with the editor's other tiles.
const TILE_RADIUS: f64 = 10.0;

/// The coarse mosaic's block size at 1x. It scales with the display scale so
/// the pixelation reads the same at any DPI.
const MOSAIC_BLOCK: f64 = 9.0;

/// The portrait card's angle, a little off square like a photo on a desk.
const CARD_ANGLE: f64 = -4.0 * std::f64::consts::PI / 180.0;

/// Transparent margin around the private card's surface, for its shadow.
const CARD_MARGIN: f64 = 16.0;

/// One full pass of the busy line.
const BUSY_PERIOD_US: f64 = 1_400_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RedactionMode {
    Everything,
    Faces,
    PrivateText,
    Draw,
}

impl RedactionMode {
    const ALL: [RedactionMode; 4] = [
        RedactionMode::Everything,
        RedactionMode::Faces,
        RedactionMode::PrivateText,
        RedactionMode::Draw,
    ];

    fn caption(self) -> &'static str {
        match self {
            RedactionMode::Everything => "Everything",
            RedactionMode::Faces => "Faces",
            RedactionMode::PrivateText => "Private text",
            RedactionMode::Draw => "Draw a mask",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            RedactionMode::Everything => "Find faces and private text automatically",
            RedactionMode::Faces => "Find faces",
            RedactionMode::PrivateText => "Find emails, numbers, keys and other private text",
            RedactionMode::Draw => "Drag a box over anything to hide it",
        }
    }

    #[cfg(test)]
    fn slug(self) -> &'static str {
        match self {
            RedactionMode::Everything => "everything",
            RedactionMode::Faces => "faces",
            RedactionMode::PrivateText => "private-text",
            RedactionMode::Draw => "draw-mask",
        }
    }
}

pub(super) struct ModeCards {
    pub widget: Widget,
    /// Puts the selected ring on one card, or clears every card.
    pub set_active: Rc<dyn Fn(Option<RedactionMode>)>,
    /// Runs the busy line on one card, or stops every busy line.
    pub set_busy: Rc<dyn Fn(Option<RedactionMode>)>,
    pub set_sensitive: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
struct Card {
    button: Button,
    area: DrawingArea,
    active: Rc<Cell<bool>>,
    busy: Rc<Cell<bool>>,
    phase: Rc<Cell<f64>>,
    busy_start: Rc<Cell<Option<i64>>>,
    running: Rc<Cell<bool>>,
}

impl Card {
    fn restart_busy(&self) {
        self.phase.set(0.0);
        self.busy_start.set(None);
    }

    fn start_tick(&self) {
        if self.running.replace(true) {
            return;
        }
        let card = self.clone();
        self.area.add_tick_callback(move |area, clock| {
            if !card.busy.get() || !animations_enabled() {
                card.running.set(false);
                return glib::ControlFlow::Break;
            }
            let start = card.busy_start.get().unwrap_or_else(|| {
                let now = clock.frame_time();
                card.busy_start.set(Some(now));
                now
            });
            card.phase
                .set(((clock.frame_time() - start) as f64 / BUSY_PERIOD_US).fract());
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

pub(super) fn build_mode_cards(on_pick: Rc<dyn Fn(RedactionMode)>) -> ModeCards {
    let grid = Grid::new();
    grid.add_css_class("recording-editor-redaction-modes");
    grid.set_column_spacing(8);
    grid.set_row_spacing(12);
    grid.set_column_homogeneous(true);
    grid.set_hexpand(true);
    grid.set_halign(Align::Fill);

    let mut cards: Vec<(RedactionMode, Card)> = Vec::new();
    for (index, mode) in RedactionMode::ALL.iter().copied().enumerate() {
        let card = build_card(mode, on_pick.clone());
        grid.attach(&card.button, (index % 2) as i32, (index / 2) as i32, 1, 1);
        cards.push((mode, card));
    }
    let cards = Rc::new(cards);

    let set_active: Rc<dyn Fn(Option<RedactionMode>)> = {
        let cards = cards.clone();
        Rc::new(move |active| {
            for (mode, card) in cards.iter() {
                let selected = active == Some(*mode);
                if card.active.get() == selected {
                    continue;
                }
                card.active.set(selected);
                if selected {
                    card.button.add_css_class(CARD_ACTIVE_CLASS);
                } else {
                    card.button.remove_css_class(CARD_ACTIVE_CLASS);
                }
                card.area.queue_draw();
            }
        })
    };

    let set_busy: Rc<dyn Fn(Option<RedactionMode>)> = {
        let cards = cards.clone();
        Rc::new(move |busy_mode| {
            for (mode, card) in cards.iter() {
                let busy = busy_mode == Some(*mode);
                if card.busy.get() == busy {
                    continue;
                }
                card.busy.set(busy);
                if busy {
                    card.restart_busy();
                    if animations_enabled() {
                        card.start_tick();
                    }
                }
                card.area.queue_draw();
            }
        })
    };

    let set_sensitive: Rc<dyn Fn(bool)> = {
        let cards = cards.clone();
        Rc::new(move |sensitive| {
            for (_, card) in cards.iter() {
                card.button.set_sensitive(sensitive);
            }
        })
    };

    ModeCards {
        widget: grid.upcast::<Widget>(),
        set_active,
        set_busy,
        set_sensitive,
    }
}

fn build_card(mode: RedactionMode, on_pick: Rc<dyn Fn(RedactionMode)>) -> Card {
    let button = Button::new();
    button.add_css_class("recording-editor-redaction-card");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_valign(Align::Fill);
    button.set_tooltip_text(Some(&t(mode.tooltip())));

    let active = Rc::new(Cell::new(false));
    let busy = Rc::new(Cell::new(false));
    let phase = Rc::new(Cell::new(0.0));
    let cache: Rc<RefCell<Option<CachedSample>>> = Rc::new(RefCell::new(None));

    let area = DrawingArea::new();
    area.add_css_class("recording-editor-redaction-art");
    area.set_content_height(SAMPLE_HEIGHT);
    area.set_hexpand(true);
    area.set_valign(Align::Fill);
    area.set_can_target(false);
    area.set_draw_func({
        let button = button.clone();
        let active = active.clone();
        let busy = busy.clone();
        let phase = phase.clone();
        let cache = cache.clone();
        move |area, cr, width, height| {
            // The first allocation can be a few pixels; wait for a size that
            // can hold a real sample instead of rendering and replacing it.
            if width < 8 || height < 8 {
                return;
            }
            let scale = area.scale_factor().max(1);
            let light = widget_is_light(area);
            let key = SampleKey::new(mode, light, width, height, scale);

            // Everything is painted inside the tile's rounded edge: the
            // picture is the tile, and the sidebar shows through the corners.
            let _ = cr.save();
            clr_path(cr);
            rounded_rect(
                cr,
                LayoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: f64::from(width),
                    height: f64::from(height),
                },
                TILE_RADIUS,
            );
            cr.clip();
            clr_path(cr);

            let mut cache = cache.borrow_mut();
            if cache.as_ref().map(|cached| cached.key) != Some(key) {
                *cache = render_sample_surface(mode, light, width, height, f64::from(scale))
                    .map(|surface| CachedSample { key, surface });
            }
            if let Some(cached) = cache.as_ref() {
                draw_cached_sample(cr, &cached.surface, f64::from(scale));
            }
            drop(cache);

            // Hover is a quiet brightening of the tile itself, never a box.
            if button.state_flags().contains(gtk4::StateFlags::PRELIGHT) {
                fill_round(
                    cr,
                    LayoutRect {
                        x: 0.0,
                        y: 0.0,
                        width: f64::from(width),
                        height: f64::from(height),
                    },
                    TILE_RADIUS,
                    [1.0, 1.0, 1.0, 0.055],
                );
            }

            let ring = tile_ring_rect(f64::from(width), f64::from(height));
            if active.get() {
                stroke_round(cr, ring, TILE_RADIUS - 1.0, ACCENT, 2.0);
            } else if button.has_visible_focus() {
                stroke_round(
                    cr,
                    ring,
                    TILE_RADIUS - 1.0,
                    [ACCENT[0], ACCENT[1], ACCENT[2], 0.55],
                    2.0,
                );
            }

            if busy.get() && animations_enabled() {
                draw_busy_line(cr, f64::from(width), f64::from(height), phase.get());
            }
            let _ = cr.restore();
        }
    });

    let column = GtkBox::new(Orientation::Vertical, 6);
    column.set_halign(Align::Fill);
    column.append(&area);
    let caption_text = t(mode.caption());
    let caption = Label::new(Some(&caption_text));
    caption.add_css_class("recording-editor-redaction-card-label");
    caption.set_xalign(0.5);
    caption.set_justify(gtk4::Justification::Center);
    // A translated caption must not set the card's minimum width; the full
    // wording stays available from the label's tooltip.
    caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    caption.set_max_width_chars(1);
    caption.set_tooltip_text(Some(&caption_text));
    column.append(&caption);
    button.set_child(Some(&column));

    // Prelight and focus-visible drive the Cairo hover wash and focus ring,
    // so a state change has to repaint the tile.
    button.connect_state_flags_changed({
        let area = area.clone();
        move |_, _| area.queue_draw()
    });

    button.connect_clicked({
        let on_pick = on_pick.clone();
        move |_| on_pick(mode)
    });

    Card {
        button,
        area,
        active,
        busy,
        phase,
        busy_start: Rc::new(Cell::new(None)),
        running: Rc::new(Cell::new(false)),
    }
}

fn animations_enabled() -> bool {
    gtk4::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

fn widget_is_light(widget: &impl IsA<Widget>) -> bool {
    let mut current = Some(widget.clone().upcast::<Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

// ── Sample cache ───────────────────────────────────────────────────────────

/// Everything a sample surface depends on. A repaint compares this and only
/// re-renders when the theme, allocation or display scale changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SampleKey {
    mode: RedactionMode,
    light: bool,
    width: i32,
    height: i32,
    scale: i32,
}

impl SampleKey {
    fn new(mode: RedactionMode, light: bool, width: i32, height: i32, scale: i32) -> Self {
        Self {
            mode,
            light,
            width,
            height,
            scale: scale.max(1),
        }
    }
}

struct CachedSample {
    key: SampleKey,
    surface: cairo::ImageSurface,
}

fn draw_cached_sample(cr: &cairo::Context, surface: &cairo::ImageSurface, scale: f64) {
    let _ = cr.save();
    // The surface is at device resolution. Scaling the context down by the
    // display scale maps its pixels back to logical size: on a 2x display one
    // surface pixel lands on one physical pixel, and at 1x the compositor
    // downsamples. This holds whether or not the context already carries the
    // display scale.
    cr.scale(1.0 / scale, 1.0 / scale);
    if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
    }
    let _ = cr.restore();
}

// ── Geometry ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
struct LayoutRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl LayoutRect {
    fn right(self) -> f64 {
        self.x + self.width
    }

    fn bottom(self) -> f64 {
        self.y + self.height
    }
}

fn tile_rect(width: f64, height: f64) -> LayoutRect {
    LayoutRect {
        x: 0.0,
        y: 0.0,
        width,
        height,
    }
}

/// The selected ring's rectangle, inset by half its own width so the stroke
/// sits fully inside the tile.
fn tile_ring_rect(width: f64, height: f64) -> LayoutRect {
    LayoutRect {
        x: 1.0,
        y: 1.0,
        width: (width - 2.0).max(1.0),
        height: (height - 2.0).max(1.0),
    }
}

/// The face area the mosaic covers: forehead through chin, ear to ear. Its
/// top row mixes skin and the hairline, which keeps the patch from reading as
/// a flat rectangle.
fn portrait_face_rect(area: LayoutRect) -> LayoutRect {
    LayoutRect {
        x: area.x + area.width * 0.25,
        y: area.y + area.height * 0.155,
        width: area.width * 0.50,
        height: area.height * 0.56,
    }
}

/// The manual selection, over the middle of the paragraph.
fn mask_rect(width: f64, height: f64) -> LayoutRect {
    LayoutRect {
        x: width * 0.33,
        y: height * 0.38,
        width: width * 0.44,
        height: height * 0.30,
    }
}

/// The round avatar on the left of the "Everything" tile. It is deliberately
/// cut by the tile's left edge.
fn avatar_rect(width: f64, height: f64) -> LayoutRect {
    let size = (height * 0.82).min(width * 0.80).max(24.0);
    LayoutRect {
        x: -(size * 0.18),
        y: (height - size) * 0.5,
        width: size,
        height: size,
    }
}

/// The two floating chips on the right of the "Everything" tile. Both run
/// past the right edge and overlap only the avatar's outer edge.
fn chip_rects(width: f64, height: f64) -> [LayoutRect; 2] {
    let x = width * 0.34;
    let chip_width = width * 0.84;
    let chip_height = (height * 0.26).max(20.0);
    [
        LayoutRect {
            x,
            y: height * 0.20,
            width: chip_width,
            height: chip_height,
        },
        LayoutRect {
            x,
            y: height * 0.56,
            width: chip_width,
            height: chip_height,
        },
    ]
}

/// The private card's placement inside the tile. The card is larger than the
/// tile and anchored near its top-left corner, so the right and bottom edges
/// bleed off and only the close-up of the card's upper-left is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CardGeometry {
    anchor_x: f64,
    anchor_y: f64,
    card_width: f64,
    card_height: f64,
    margin: f64,
}

fn private_card_geometry(width: f64, height: f64) -> CardGeometry {
    CardGeometry {
        anchor_x: width * 0.02,
        anchor_y: -(height * 0.01),
        card_width: width * 1.5,
        card_height: height * 1.35,
        margin: CARD_MARGIN,
    }
}

fn device_rect(rect: LayoutRect, scale: f64) -> CensorRect {
    CensorRect {
        x: (rect.x * scale).floor() as i32,
        y: (rect.y * scale).floor() as i32,
        width: (rect.width * scale).ceil().max(1.0) as i32,
        height: (rect.height * scale).ceil().max(1.0) as i32,
    }
}

/// Pick the blur amount that gives `logical_radius` at 1x. The editor's blur
/// works in device pixels, so the amount has to climb with the display scale.
fn blur_amount_for_radius(logical_radius: f64, scale: f64) -> f64 {
    let radius = (logical_radius.max(1.2) * scale.max(1.0)).max(1.2);
    (((radius - 1.2) / 7.8) * 25.0).clamp(0.0, 25.0)
}

// ── Render pipeline ────────────────────────────────────────────────────────

struct BlurOp {
    rect: LayoutRect,
    radius: f64,
}

struct CensorOp {
    rect: LayoutRect,
    block: f64,
}

#[derive(Default)]
struct SampleOps {
    blur: Vec<BlurOp>,
    censor: Vec<CensorOp>,
}

impl SampleOps {
    fn blur(&mut self, rect: LayoutRect, radius: f64) {
        self.blur.push(BlurOp { rect, radius });
    }

    fn censor(&mut self, rect: LayoutRect, block: f64) {
        self.censor.push(CensorOp { rect, block });
    }
}

fn render_sample_surface(
    mode: RedactionMode,
    light: bool,
    width: i32,
    height: i32,
    scale: f64,
) -> Option<cairo::ImageSurface> {
    if width <= 0 || height <= 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let pixel_width = (f64::from(width) * scale).round().max(1.0) as i32;
    let pixel_height = (f64::from(height) * scale).round().max(1.0) as i32;
    let logical_width = f64::from(pixel_width) / scale;
    let logical_height = f64::from(pixel_height) / scale;

    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, pixel_width, pixel_height).ok()?;

    let ops = {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(scale, scale);
        let pango_context = pangocairo::functions::create_context(&cr);
        set_font_options(&pango_context);
        draw_sample_base(
            mode,
            &cr,
            &pango_context,
            light,
            logical_width,
            logical_height,
            scale,
        )
    };
    surface.flush();

    let stride = surface.stride() as usize;
    let mut image = {
        let data = surface.data().ok()?;
        cairo_argb_to_rgba_image(pixel_width as u32, pixel_height as u32, stride, &data)
    };

    for blur in &ops.blur {
        apply_hybrid_blur(
            &mut image,
            device_rect(blur.rect, scale),
            blur_amount_for_radius(blur.radius, scale),
        );
    }
    for censor in &ops.censor {
        apply_censor_rect(
            &mut image,
            device_rect(censor.rect, scale),
            (censor.block * scale).round().max(2.0),
        );
    }

    let surface = rgba_image_to_surface(&image)?;

    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(scale, scale);
        match mode {
            RedactionMode::PrivateText => {
                composite_private_card(&cr, light, logical_width, logical_height, scale)
            }
            RedactionMode::Draw => draw_mask_overlay(&cr, logical_width, logical_height),
            RedactionMode::Everything | RedactionMode::Faces => {}
        }
    }
    surface.flush();

    Some(surface)
}

#[allow(clippy::too_many_arguments)]
fn draw_sample_base(
    mode: RedactionMode,
    cr: &cairo::Context,
    pango_context: &pango::Context,
    light: bool,
    width: f64,
    height: f64,
    scale: f64,
) -> SampleOps {
    let mut ops = SampleOps::default();
    let ink = ink(light);
    match mode {
        RedactionMode::Everything => {
            for rect in draw_everything_sample(cr, pango_context, &ink, width, height, scale) {
                ops.censor(rect, MOSAIC_BLOCK);
            }
        }
        RedactionMode::Faces => {
            draw_face_sample(cr, width, height);
            // The whole frame gets a photographic softness; the hair above
            // the mosaic stays blurred while the face is pixelated after it.
            ops.blur(tile_rect(width, height), 3.0);
            ops.censor(portrait_face_rect(tile_rect(width, height)), MOSAIC_BLOCK);
        }
        RedactionMode::PrivateText => {
            fill_rect(cr, tile_rect(width, height), ink.surface);
        }
        RedactionMode::Draw => {
            let rect = draw_mask_sample(cr, pango_context, &ink, width, height);
            ops.censor(rect, MOSAIC_BLOCK);
        }
    }
    ops
}

// ── Samples ────────────────────────────────────────────────────────────────

fn draw_face_sample(cr: &cairo::Context, width: f64, height: f64) {
    draw_portrait(cr, tile_rect(width, height));
}

/// A head-and-shoulders portrait composed for a tight crop: the head fills
/// most of the frame and the shoulders run off the bottom edge. Features are
/// painted with real light and shadow so the mosaic laid over them keeps a
/// face's structure instead of turning into a flat tan rectangle.
fn draw_portrait(cr: &cairo::Context, area: LayoutRect) {
    let (x, y, w, h) = (area.x, area.y, area.width, area.height);
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let _ = cr.save();
    cr.rectangle(x, y, w, h);
    cr.clip();
    cr.new_path();

    // A warm grey room behind the subject: a shaded wall, a pool of window
    // light at the upper left and a cooler corner on the right.
    let room = cairo::LinearGradient::new(x, y, x + w * 0.30, y + h);
    room.add_color_stop_rgba(0.0, 0.345, 0.310, 0.275, 1.0);
    room.add_color_stop_rgba(0.55, 0.245, 0.220, 0.196, 1.0);
    room.add_color_stop_rgba(1.0, 0.165, 0.150, 0.136, 1.0);
    cr.set_source(&room).ok();
    cr.paint().ok();

    let warm = cairo::RadialGradient::new(
        x + w * 0.20,
        y + h * 0.10,
        0.0,
        x + w * 0.20,
        y + h * 0.10,
        w * 0.85,
    );
    warm.add_color_stop_rgba(0.0, 0.78, 0.60, 0.44, 0.55);
    warm.add_color_stop_rgba(0.50, 0.50, 0.38, 0.28, 0.22);
    warm.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    cr.set_source(&warm).ok();
    cr.paint().ok();

    let cool = cairo::RadialGradient::new(
        x + w * 0.96,
        y + h * 0.16,
        0.0,
        x + w * 0.96,
        y + h * 0.16,
        w * 0.72,
    );
    cool.add_color_stop_rgba(0.0, 0.30, 0.36, 0.42, 0.42);
    cool.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    cr.set_source(&cool).ok();
    cr.paint().ok();

    // Shoulders: a broad ellipse whose crown crosses the frame low, so the
    // chin and collar are both near the bottom edge.
    let shoulder = cairo::LinearGradient::new(0.0, y + h * 0.64, 0.0, y + h * 1.02);
    shoulder.add_color_stop_rgba(0.0, 0.315, 0.345, 0.395, 1.0);
    shoulder.add_color_stop_rgba(1.0, 0.115, 0.130, 0.160, 1.0);
    ellipse_path(cr, x + w * 0.50, y + h * 1.14, w * 0.64, h * 0.48);
    cr.set_source(&shoulder).ok();
    cr.fill().ok();

    // Neck and jaw shadow.
    fill_round(
        cr,
        LayoutRect {
            x: x + w * 0.425,
            y: y + h * 0.63,
            width: w * 0.15,
            height: h * 0.25,
        },
        w * 0.04,
        [0.60, 0.43, 0.325, 1.0],
    );
    fill_ellipse(
        cr,
        x + w * 0.50,
        y + h * 0.705,
        w * 0.078,
        h * 0.032,
        [0.43, 0.29, 0.225, 0.55],
    );

    // Ears sit under the hair mass so only their outer curve shows.
    for side in [-1.0_f64, 1.0] {
        fill_ellipse(
            cr,
            x + w * 0.50 + side * w * 0.252,
            y + h * 0.45,
            w * 0.032,
            h * 0.058,
            [0.66, 0.47, 0.36, 1.0],
        );
    }

    // Hair mass behind the face.
    fill_ellipse(
        cr,
        x + w * 0.50,
        y + h * 0.405,
        w * 0.305,
        h * 0.335,
        [0.082, 0.062, 0.050, 1.0],
    );

    // The face is a radial skin gradient, not a flat fill.
    let cx = x + w * 0.50;
    let cy = y + h * 0.435;
    let rx = w * 0.25;
    let ry = h * 0.28;
    let skin = cairo::RadialGradient::new(
        cx - rx * 0.35,
        cy - ry * 0.45,
        rx * 0.10,
        cx + rx * 0.15,
        cy + ry * 0.20,
        rx * 1.50,
    );
    skin.add_color_stop_rgba(0.0, 0.955, 0.795, 0.650, 1.0);
    skin.add_color_stop_rgba(0.55, 0.845, 0.655, 0.510, 1.0);
    skin.add_color_stop_rgba(1.0, 0.665, 0.475, 0.355, 1.0);
    ellipse_path(cr, cx, cy, rx, ry);
    cr.set_source(&skin).ok();
    cr.fill().ok();

    // Fringe and side locks are clipped to the face so they follow its edge.
    let _ = cr.save();
    ellipse_path(cr, cx, cy, rx, ry);
    cr.clip();
    cr.new_path();
    fill_ellipse(
        cr,
        cx,
        cy - ry * 0.78,
        rx * 1.02,
        ry * 0.42,
        [0.100, 0.075, 0.060, 1.0],
    );
    fill_ellipse(
        cr,
        cx - rx * 0.94,
        cy - ry * 0.14,
        rx * 0.18,
        ry * 0.55,
        [0.105, 0.080, 0.062, 1.0],
    );
    fill_ellipse(
        cr,
        cx + rx * 0.94,
        cy - ry * 0.14,
        rx * 0.18,
        ry * 0.55,
        [0.105, 0.080, 0.062, 1.0],
    );
    // Temple shading where the light falls away.
    fill_ellipse(
        cr,
        cx - rx * 0.80,
        cy - ry * 0.04,
        rx * 0.14,
        ry * 0.26,
        [0.55, 0.39, 0.30, 0.30],
    );
    fill_ellipse(
        cr,
        cx + rx * 0.80,
        cy - ry * 0.04,
        rx * 0.14,
        ry * 0.26,
        [0.55, 0.39, 0.30, 0.30],
    );
    let _ = cr.restore();

    // Features under the mosaic: their contrast is what makes the patch read
    // as a face rather than a tinted rectangle.
    let eye_y = cy - ry * 0.10;
    for side in [-1.0_f64, 1.0] {
        fill_ellipse(
            cr,
            cx + side * rx * 0.35,
            eye_y,
            rx * 0.155,
            ry * 0.055,
            [0.27, 0.19, 0.15, 0.55],
        );
        fill_ellipse(
            cr,
            cx + side * rx * 0.35,
            eye_y,
            rx * 0.055,
            ry * 0.028,
            [0.115, 0.085, 0.070, 0.85],
        );
    }
    line(
        cr,
        cx - rx * 0.56,
        eye_y - ry * 0.17,
        cx - rx * 0.18,
        eye_y - ry * 0.20,
        [0.15, 0.11, 0.085, 0.80],
        ry * 0.045,
    );
    line(
        cr,
        cx + rx * 0.18,
        eye_y - ry * 0.20,
        cx + rx * 0.56,
        eye_y - ry * 0.17,
        [0.15, 0.11, 0.085, 0.80],
        ry * 0.045,
    );

    // Nose bridge catches the light; the tip casts a small shadow.
    fill_ellipse(
        cr,
        cx,
        cy + ry * 0.07,
        rx * 0.075,
        ry * 0.20,
        [0.90, 0.72, 0.57, 0.35],
    );
    fill_ellipse(
        cr,
        cx,
        cy + ry * 0.30,
        rx * 0.105,
        ry * 0.045,
        [0.60, 0.42, 0.32, 0.45],
    );

    // Cheek light and the mouth's shadow.
    fill_ellipse(
        cr,
        cx - rx * 0.48,
        cy + ry * 0.12,
        rx * 0.15,
        ry * 0.13,
        [0.94, 0.72, 0.56, 0.20],
    );
    fill_ellipse(
        cr,
        cx + rx * 0.48,
        cy + ry * 0.12,
        rx * 0.15,
        ry * 0.13,
        [0.94, 0.72, 0.56, 0.16],
    );
    fill_ellipse(
        cr,
        cx,
        cy + ry * 0.55,
        rx * 0.27,
        ry * 0.052,
        [0.545, 0.300, 0.270, 0.90],
    );
    fill_ellipse(
        cr,
        cx,
        cy + ry * 0.588,
        rx * 0.20,
        ry * 0.022,
        [0.410, 0.225, 0.210, 0.55],
    );
    fill_ellipse(
        cr,
        cx,
        cy + ry * 0.79,
        rx * 0.22,
        ry * 0.050,
        [0.56, 0.40, 0.31, 0.18],
    );

    // A photo-like falloff at the edges; the blur pass softens it into the
    // rest of the frame so nothing keeps a hard vector edge.
    let outer = ((w * w + h * h).sqrt() * 0.5 * 1.08).max(1.0);
    let vignette = cairo::RadialGradient::new(
        x + w * 0.48,
        y + h * 0.40,
        outer * 0.58,
        x + w * 0.48,
        y + h * 0.40,
        outer,
    );
    vignette.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
    vignette.add_color_stop_rgba(0.62, 0.0, 0.0, 0.0, 0.0);
    vignette.add_color_stop_rgba(1.0, 0.02, 0.015, 0.01, 0.34);
    cr.set_source(&vignette).ok();
    cr.paint().ok();

    let _ = cr.restore();
}

fn draw_everything_sample(
    cr: &cairo::Context,
    context: &pango::Context,
    ink: &Ink,
    width: f64,
    height: f64,
    scale: f64,
) -> Vec<LayoutRect> {
    fill_rect(cr, tile_rect(width, height), ink.surface);
    composite_avatar(cr, width, height, scale);
    draw_chips(cr, context, ink, width, height)
}

/// Two floating contact chips, the top one with an address and the bottom one
/// with a number whose leading country code stays readable.
fn draw_chips(
    cr: &cairo::Context,
    context: &pango::Context,
    ink: &Ink,
    width: f64,
    height: f64,
) -> Vec<LayoutRect> {
    let chips = chip_rects(width, height);
    let mut censors = Vec::new();

    for (index, chip) in chips.iter().enumerate() {
        // A soft, layered shadow that stays inside the tile's quiet surface.
        for (spread, alpha) in [(5.0, 0.10), (2.5, 0.10)] {
            fill_round(
                cr,
                LayoutRect {
                    x: chip.x - spread,
                    y: chip.y - spread + 2.0,
                    width: chip.width + spread * 2.0,
                    height: chip.height + spread * 2.0,
                },
                13.0 + spread,
                [0.0, 0.0, 0.0, alpha],
            );
        }

        fill_round(cr, *chip, 13.0, ink.chip);
        stroke_round(cr, *chip, 13.0, ink.chip_edge, 1.0);

        let _ = cr.save();
        clr_path(cr);
        rounded_rect(cr, *chip, 13.0);
        cr.clip();
        clr_path(cr);

        let text_top = chip.y + (chip.height - 16.0) * 0.5;

        if index == 0 {
            draw_envelope_glyph(cr, chip.x + 12.0, chip.y + chip.height * 0.5, ink.dim);
            let (text_width, text_height) = draw_text_line(
                cr,
                context,
                "alex.rivera@mailbox.org",
                chip.x + 32.0,
                text_top,
                12.0,
                pango::Weight::Normal,
                ink.text,
                None,
            );
            censors.push(LayoutRect {
                x: chip.x + 31.0,
                y: text_top - 1.0,
                width: text_width + 2.0,
                height: text_height + 2.0,
            });
        } else {
            draw_phone_glyph(cr, chip.x + 12.0, chip.y + chip.height * 0.5, ink.dim);
            let (code_width, code_height) = draw_text_line(
                cr,
                context,
                "+1",
                chip.x + 30.0,
                text_top,
                12.0,
                pango::Weight::Medium,
                ink.text,
                None,
            );
            let (rest_width, rest_height) = draw_text_line(
                cr,
                context,
                " 555 017 8842",
                chip.x + 30.0 + code_width,
                text_top,
                12.0,
                pango::Weight::Normal,
                ink.text,
                None,
            );
            censors.push(LayoutRect {
                x: chip.x + 30.0 + code_width,
                y: text_top - 1.0,
                width: rest_width + 2.0,
                height: rest_height.max(code_height) + 2.0,
            });
        }
        let _ = cr.restore();
    }
    censors
}

fn draw_envelope_glyph(cr: &cairo::Context, x: f64, center_y: f64, color: [f64; 4]) {
    let width = 13.0;
    let height = 9.5;
    let y = center_y - height * 0.5;
    stroke_round(
        cr,
        LayoutRect {
            x,
            y,
            width,
            height,
        },
        2.0,
        color,
        1.5,
    );
    line(
        cr,
        x + 1.2,
        y + 1.8,
        x + width * 0.5,
        y + height * 0.64,
        color,
        1.5,
    );
    line(
        cr,
        x + width - 1.2,
        y + 1.8,
        x + width * 0.5,
        y + height * 0.64,
        color,
        1.5,
    );
}

fn draw_phone_glyph(cr: &cairo::Context, x: f64, center_y: f64, color: [f64; 4]) {
    let width = 9.5;
    let height = 14.0;
    let y = center_y - height * 0.5;
    stroke_round(
        cr,
        LayoutRect {
            x,
            y,
            width,
            height,
        },
        2.5,
        color,
        1.5,
    );
    line(
        cr,
        x + width * 0.32,
        y + height - 2.8,
        x + width * 0.68,
        y + height - 2.8,
        color,
        1.5,
    );
}

// ── Private card ───────────────────────────────────────────────────────────

fn composite_private_card(cr: &cairo::Context, light: bool, width: f64, height: f64, scale: f64) {
    let geometry = private_card_geometry(width, height);
    let Some(surface) = render_private_card_surface(&geometry, scale, light) else {
        return;
    };

    let _ = cr.save();
    cr.translate(geometry.anchor_x, geometry.anchor_y);
    cr.rotate(CARD_ANGLE);
    cr.scale(1.0 / scale, 1.0 / scale);
    if cr
        .set_source_surface(&surface, -geometry.margin, -geometry.margin)
        .is_ok()
    {
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
    }
    let _ = cr.restore();
}

fn render_private_card_surface(
    geometry: &CardGeometry,
    scale: f64,
    light: bool,
) -> Option<cairo::ImageSurface> {
    let logical_width = geometry.card_width + geometry.margin * 2.0;
    let logical_height = geometry.card_height + geometry.margin * 2.0;
    let pixel_width = (logical_width * scale).round().max(1.0) as i32;
    let pixel_height = (logical_height * scale).round().max(1.0) as i32;

    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, pixel_width, pixel_height).ok()?;

    let censors = {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(scale, scale);
        let pango_context = pangocairo::functions::create_context(&cr);
        set_font_options(&pango_context);
        draw_private_card(&cr, &pango_context, light, geometry)
    };
    surface.flush();

    let stride = surface.stride() as usize;
    let mut image = {
        let data = surface.data().ok()?;
        cairo_argb_to_rgba_image(pixel_width as u32, pixel_height as u32, stride, &data)
    };
    for rect in censors {
        apply_censor_rect(
            &mut image,
            device_rect(rect, scale),
            (MOSAIC_BLOCK * scale).round().max(2.0),
        );
    }

    rgba_image_to_surface(&image)
}

/// Draws the card unrotated inside its own surface, then pixelates the parts
/// that need it before the surface is rotated onto the tile. Drawing the card
/// flat keeps the censors honest rectangles rather than skewed quads.
fn draw_private_card(
    cr: &cairo::Context,
    context: &pango::Context,
    light: bool,
    geometry: &CardGeometry,
) -> Vec<LayoutRect> {
    let card = LayoutRect {
        x: geometry.margin,
        y: geometry.margin,
        width: geometry.card_width,
        height: geometry.card_height,
    };
    let radius = card.height * 0.115;

    // A soft stacked shadow. It is drawn before the card and stays under it.
    let shadow_scale = if light { 1.15_f64 } else { 1.0 };
    for (spread, alpha) in [(11.0, 0.045), (6.5, 0.055), (3.0, 0.070)] {
        fill_round(
            cr,
            LayoutRect {
                x: card.x - spread,
                y: card.y - spread + 3.0,
                width: card.width + spread * 2.0,
                height: card.height + spread * 2.0,
            },
            radius + spread,
            [0.0, 0.0, 0.0, (alpha * shadow_scale).min(1.0)],
        );
    }

    // Graphite body with a quiet diagonal falloff.
    let graphite = cairo::LinearGradient::new(card.x, card.y, card.right(), card.bottom());
    graphite.add_color_stop_rgba(0.0, 0.205, 0.215, 0.235, 1.0);
    graphite.add_color_stop_rgba(0.50, 0.155, 0.165, 0.185, 1.0);
    graphite.add_color_stop_rgba(1.0, 0.125, 0.135, 0.155, 1.0);
    clr_path(cr);
    rounded_rect(cr, card, radius);
    cr.set_source(&graphite).ok();
    cr.fill().ok();

    // A hairline of light along the card's edge separates graphite from the
    // tile's quieter surface without reading as a frame.
    stroke_round(cr, card, radius, [1.0, 1.0, 1.0, 0.07], 1.0);

    let _ = cr.save();
    clr_path(cr);
    rounded_rect(cr, card, radius);
    cr.clip();
    clr_path(cr);

    // A broad diagonal sheen, the way a matte card catches a window.
    let sheen = cairo::LinearGradient::new(
        card.x - card.width * 0.10,
        card.y + card.height * 0.05,
        card.x + card.width * 1.05,
        card.y + card.height * 0.95,
    );
    sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.0);
    sheen.add_color_stop_rgba(0.38, 1.0, 1.0, 1.0, 0.075);
    sheen.add_color_stop_rgba(0.52, 1.0, 1.0, 1.0, 0.025);
    sheen.add_color_stop_rgba(0.68, 1.0, 1.0, 1.0, 0.0);
    cr.set_source(&sheen).ok();
    cr.paint().ok();

    // Gold chip with its contact grid.
    let chip = LayoutRect {
        x: card.x + card.width * 0.085,
        y: card.y + card.height * 0.115,
        width: card.width * 0.18,
        height: card.height * 0.17,
    };
    let gold = cairo::LinearGradient::new(chip.x, chip.y, chip.x, chip.bottom());
    gold.add_color_stop_rgba(0.0, 0.965, 0.835, 0.535, 1.0);
    gold.add_color_stop_rgba(0.50, 0.860, 0.690, 0.360, 1.0);
    gold.add_color_stop_rgba(1.0, 0.680, 0.510, 0.230, 1.0);
    clr_path(cr);
    rounded_rect(cr, chip, chip.height * 0.16);
    cr.set_source(&gold).ok();
    cr.fill().ok();

    let contact = [0.520, 0.380, 0.160, 0.75];
    line(
        cr,
        chip.x + chip.width * 0.12,
        chip.y + chip.height * 0.34,
        chip.right() - chip.width * 0.10,
        chip.y + chip.height * 0.34,
        contact,
        1.0,
    );
    line(
        cr,
        chip.x + chip.width * 0.12,
        chip.y + chip.height * 0.66,
        chip.right() - chip.width * 0.10,
        chip.y + chip.height * 0.66,
        contact,
        1.0,
    );
    line(
        cr,
        chip.x + chip.width * 0.52,
        chip.y + chip.height * 0.34,
        chip.x + chip.width * 0.52,
        chip.y + chip.height * 0.66,
        contact,
        1.0,
    );

    // Three contactless arcs to the right of the chip.
    let arcs_x = chip.right() + card.width * 0.065;
    let arcs_y = chip.y + chip.height * 0.55;
    for (arc_radius, alpha) in [
        (card.height * 0.045, 0.88),
        (card.height * 0.077, 0.62),
        (card.height * 0.108, 0.38),
    ] {
        clr_path(cr);
        cr.arc(arcs_x, arcs_y, arc_radius, -0.95, 0.95);
        paint(cr, [0.88, 0.87, 0.845, alpha]);
        cr.set_line_width(1.5);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.stroke().ok();
    }

    // The number row is large. Only the first group stays crisp; the censor
    // rect covers everything after it, and the block size is the same coarse
    // one the other samples use.
    let text_x = card.x + card.width * 0.085;
    let number_top = card.y + card.height * 0.34;
    let number_color = [0.950, 0.940, 0.910, 0.92];
    let number = base_layout(context, "4921 7730 1184 0263", 15.0, pango::Weight::Medium);
    let (number_width, number_height) = layout_size(&number);
    draw_layout(cr, &number, text_x, number_top, number_color);

    let prefix = base_layout(context, "4921 ", 15.0, pango::Weight::Medium);
    let (prefix_width, _) = layout_size(&prefix);
    let censor_start = text_x + prefix_width;
    let censor_end = (text_x + number_width + 1.0).min(card.right() - 1.0);
    let mut censors = Vec::new();
    if censor_end > censor_start {
        censors.push(LayoutRect {
            x: censor_start,
            y: number_top - 1.0,
            width: censor_end - censor_start,
            height: number_height + 2.0,
        });
    }

    // Name in a crisp, small caps row.
    draw_text_line(
        cr,
        context,
        "ALEX RIVERA",
        text_x,
        card.y + card.height * 0.52,
        8.5,
        pango::Weight::Medium,
        [0.910, 0.900, 0.865, 0.86],
        None,
    );

    // Handle row, pixelated like the rest of the private details.
    let handle_top = card.y + card.height * 0.62;
    let (handle_width, handle_height) = draw_text_line(
        cr,
        context,
        "@alex.rivera",
        text_x,
        handle_top,
        11.0,
        pango::Weight::Normal,
        [0.850, 0.845, 0.820, 0.72],
        None,
    );
    let handle_end = (text_x + handle_width + 2.0).min(card.right() - 1.0);
    if handle_end > text_x {
        censors.push(LayoutRect {
            x: text_x - 1.0,
            y: handle_top - 1.0,
            width: handle_end - text_x,
            height: handle_height + 2.0,
        });
    }

    let _ = cr.restore();
    censors
}

// ── Manual mask ────────────────────────────────────────────────────────────

fn draw_mask_sample(
    cr: &cairo::Context,
    context: &pango::Context,
    ink: &Ink,
    width: f64,
    height: f64,
) -> LayoutRect {
    fill_rect(cr, tile_rect(width, height), ink.surface);

    // A close-up of a paragraph: the layout is wider than the tile and starts
    // outside its left edge, so both sides of every line are cropped.
    let paragraph = pango::Layout::new(context);
    let mut description = pango::FontDescription::new();
    description.set_family(crate::typography::UI_FONT_FAMILY);
    description.set_absolute_size(15.0 * f64::from(pango::SCALE));
    description.set_weight(pango::Weight::Normal);
    paragraph.set_font_description(Some(&description));
    paragraph
        .set_text("Invoice approved. Confirm the account and routing details before Thursday.");
    paragraph.set_width((width * 1.6 * f64::from(pango::SCALE)).round().max(1.0) as i32);
    paragraph.set_wrap(pango::WrapMode::WordChar);
    draw_layout(
        cr,
        &paragraph,
        -width * 0.28,
        height * 0.10,
        [ink.text[0], ink.text[1], ink.text[2], 0.92],
    );

    mask_rect(width, height)
}

fn draw_mask_overlay(cr: &cairo::Context, width: f64, height: f64) {
    let rect = mask_rect(width, height);
    let accent = [ACCENT[0], ACCENT[1], ACCENT[2], 1.0];

    // The selection outline.
    let _ = cr.save();
    clr_path(cr);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    paint(cr, accent);
    cr.set_line_width(1.5);
    cr.stroke().ok();

    // Four square handles: white fill, accent stroke.
    let handle = 7.0;
    for (cx, cy) in [
        (rect.x, rect.y),
        (rect.right(), rect.y),
        (rect.x, rect.bottom()),
        (rect.right(), rect.bottom()),
    ] {
        fill_rect(
            cr,
            LayoutRect {
                x: cx - handle * 0.5,
                y: cy - handle * 0.5,
                width: handle,
                height: handle,
            },
            [1.0, 1.0, 1.0, 1.0],
        );
        clr_path(cr);
        cr.rectangle(cx - handle * 0.5, cy - handle * 0.5, handle, handle);
        paint(cr, accent);
        cr.set_line_width(1.5);
        cr.stroke().ok();
    }
    let _ = cr.restore();

    // The pointer rests on the bottom-right handle.
    draw_pointer(cr, rect.right(), rect.bottom());
}

fn draw_pointer(cr: &cairo::Context, tip_x: f64, tip_y: f64) {
    let _ = cr.save();
    cr.translate(tip_x, tip_y);

    // A faint shadow, then the black body with its white outline.
    pointer_path(cr, 1.2, 1.6);
    paint(cr, [0.0, 0.0, 0.0, 0.28]);
    cr.fill().ok();

    pointer_path(cr, 0.0, 0.0);
    paint(cr, [0.05, 0.06, 0.08, 0.97]);
    cr.fill_preserve().ok();
    paint(cr, [1.0, 1.0, 1.0, 0.95]);
    cr.set_line_width(1.5);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.stroke().ok();

    let _ = cr.restore();
}

fn pointer_path(cr: &cairo::Context, dx: f64, dy: f64) {
    clr_path(cr);
    cr.move_to(dx, dy);
    cr.line_to(dx + 0.2, dy + 19.8);
    cr.line_to(dx + 4.86, dy + 15.48);
    cr.line_to(dx + 8.28, dy + 22.32);
    cr.line_to(dx + 11.16, dy + 20.88);
    cr.line_to(dx + 7.92, dy + 14.22);
    cr.line_to(dx + 14.40, dy + 13.86);
    cr.close_path();
}

// ── Avatar ─────────────────────────────────────────────────────────────────

fn composite_avatar(cr: &cairo::Context, width: f64, height: f64, scale: f64) {
    let avatar = avatar_rect(width, height);
    let avatar_pixels = (avatar.width * scale).round().max(4.0) as i32;
    let Some(surface) = render_avatar_surface(avatar_pixels, scale) else {
        return;
    };

    let _ = cr.save();
    cr.arc(
        avatar.x + avatar.width * 0.5,
        avatar.y + avatar.height * 0.5,
        (avatar.width * 0.5 - 0.5).max(1.0),
        0.0,
        TAU,
    );
    cr.clip();
    cr.new_path();
    cr.translate(avatar.x, avatar.y);
    cr.scale(1.0 / scale, 1.0 / scale);
    if cr.set_source_surface(&surface, 0.0, 0.0).is_ok() {
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
    }
    let _ = cr.restore();
}

fn render_avatar_surface(size_px: i32, scale: f64) -> Option<cairo::ImageSurface> {
    if size_px <= 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let size = f64::from(size_px) / scale;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size_px, size_px).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(scale, scale);
        draw_portrait(
            &cr,
            LayoutRect {
                x: 0.0,
                y: 0.0,
                width: size,
                height: size,
            },
        );
    }
    surface.flush();

    let stride = surface.stride() as usize;
    let mut image = {
        let data = surface.data().ok()?;
        cairo_argb_to_rgba_image(size_px as u32, size_px as u32, stride, &data)
    };

    let area = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: size,
        height: size,
    };
    apply_hybrid_blur(
        &mut image,
        device_rect(area, scale),
        blur_amount_for_radius(1.2, scale),
    );
    let face = portrait_face_rect(area);
    let block = (face.width / 6.0).clamp(6.0, 9.0);
    apply_censor_rect(
        &mut image,
        device_rect(face, scale),
        (block * scale).round().max(2.0),
    );

    rgba_image_to_surface(&image)
}

// ── Busy line ──────────────────────────────────────────────────────────────

fn draw_busy_line(cr: &cairo::Context, width: f64, height: f64, phase: f64) {
    if width <= 4.0 || height <= 2.0 {
        return;
    }
    let segment = (width * 0.34).clamp(16.0, 44.0);
    let x = phase.clamp(0.0, 1.0) * (width + segment) - segment;
    let start = x.max(0.0);
    let end = (x + segment).min(width);
    if end <= start {
        return;
    }
    let _ = cr.save();
    clr_path(cr);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(2.0);
    paint(cr, ACCENT);
    cr.move_to(start, height - 1.5);
    cr.line_to(end, height - 1.5);
    cr.stroke().ok();
    let _ = cr.restore();
}

// ── Theme ink ──────────────────────────────────────────────────────────────

struct Ink {
    /// The tile's own surface, one step lighter than the sidebar.
    surface: [f64; 4],
    text: [f64; 4],
    dim: [f64; 4],
    chip: [f64; 4],
    chip_edge: [f64; 4],
}

fn ink(light: bool) -> Ink {
    if light {
        Ink {
            surface: [0.925, 0.933, 0.945, 1.0],
            text: [0.10, 0.11, 0.14, 1.0],
            dim: [0.36, 0.39, 0.44, 1.0],
            chip: [1.0, 1.0, 1.0, 1.0],
            chip_edge: [0.07, 0.09, 0.12, 0.08],
        }
    } else {
        Ink {
            surface: [0.149, 0.153, 0.169, 1.0],
            text: [0.90, 0.91, 0.93, 1.0],
            dim: [0.58, 0.60, 0.65, 1.0],
            chip: [0.196, 0.203, 0.227, 1.0],
            chip_edge: [1.0, 1.0, 1.0, 0.06],
        }
    }
}

// ── Type ───────────────────────────────────────────────────────────────────

fn set_font_options(context: &pango::Context) {
    if let Ok(mut options) = cairo::FontOptions::new() {
        options.set_hint_style(cairo::HintStyle::None);
        options.set_hint_metrics(cairo::HintMetrics::Off);
        pangocairo::functions::context_set_font_options(context, Some(&options));
    }
}

fn base_layout(
    context: &pango::Context,
    text: &str,
    size: f64,
    weight: pango::Weight,
) -> pango::Layout {
    let layout = pango::Layout::new(context);
    let mut description = pango::FontDescription::new();
    description.set_family(crate::typography::UI_FONT_FAMILY);
    description.set_absolute_size(size * f64::from(pango::SCALE));
    description.set_weight(weight);
    layout.set_font_description(Some(&description));
    layout.set_text(text);
    layout
}

fn layout_size(layout: &pango::Layout) -> (f64, f64) {
    let (_, logical) = layout.extents();
    (
        f64::from(logical.width()) / f64::from(pango::SCALE),
        f64::from(logical.height()) / f64::from(pango::SCALE),
    )
}

fn draw_layout(cr: &cairo::Context, layout: &pango::Layout, x: f64, y: f64, color: [f64; 4]) {
    cr.move_to(x, y);
    paint(cr, color);
    pangocairo::functions::show_layout(cr, layout);
    // Text leaves the move-to origin in the path; drop it so the next shape
    // is the only thing the next fill or stroke sees.
    clr_path(cr);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_line(
    cr: &cairo::Context,
    context: &pango::Context,
    text: &str,
    x: f64,
    y: f64,
    size: f64,
    weight: pango::Weight,
    color: [f64; 4],
    max_width: Option<f64>,
) -> (f64, f64) {
    let layout = base_layout(context, text, size, weight);
    let (natural_width, natural_height) = layout_size(&layout);
    let drawn_width = max_width.map_or(natural_width, |max| natural_width.min(max));
    if let Some(max) = max_width {
        if natural_width > max + 0.5 {
            layout.set_width((max * f64::from(pango::SCALE)).round().max(1.0) as i32);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            layout.set_single_paragraph_mode(true);
        }
    }
    draw_layout(cr, &layout, x, y, color);
    (drawn_width, natural_height)
}

// ── Cairo helpers ──────────────────────────────────────────────────────────

fn paint(cr: &cairo::Context, color: [f64; 4]) {
    cr.set_source_rgba(color[0], color[1], color[2], color[3]);
}

/// Cairo's `clip` and `fill` consume the current path, but text leaves the
/// move-to origin behind. Resetting it before every shape keeps one drawing
/// operation from inheriting another's leftovers.
fn clr_path(cr: &cairo::Context) {
    cr.new_path();
}

fn fill_rect(cr: &cairo::Context, rect: LayoutRect, color: [f64; 4]) {
    clr_path(cr);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    paint(cr, color);
    cr.fill().ok();
}

fn rounded_rect(cr: &cairo::Context, rect: LayoutRect, radius: f64) {
    let radius = radius
        .max(0.0)
        .min(rect.width.abs() * 0.5)
        .min(rect.height.abs() * 0.5);
    cr.new_sub_path();
    cr.arc(
        rect.x + rect.width - radius,
        rect.y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    cr.arc(
        rect.x + rect.width - radius,
        rect.y + rect.height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    cr.arc(
        rect.x + radius,
        rect.y + rect.height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        rect.x + radius,
        rect.y + radius,
        radius,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}

fn fill_round(cr: &cairo::Context, rect: LayoutRect, radius: f64, color: [f64; 4]) {
    clr_path(cr);
    rounded_rect(cr, rect, radius);
    paint(cr, color);
    cr.fill().ok();
}

fn stroke_round(
    cr: &cairo::Context,
    rect: LayoutRect,
    radius: f64,
    color: [f64; 4],
    line_width: f64,
) {
    clr_path(cr);
    rounded_rect(cr, rect, radius);
    paint(cr, color);
    cr.set_line_width(line_width);
    cr.stroke().ok();
}

fn line(cr: &cairo::Context, x0: f64, y0: f64, x1: f64, y1: f64, color: [f64; 4], width: f64) {
    clr_path(cr);
    cr.move_to(x0, y0);
    cr.line_to(x1, y1);
    paint(cr, color);
    cr.set_line_width(width);
    cr.stroke().ok();
}

fn ellipse_path(cr: &cairo::Context, center_x: f64, center_y: f64, radius_x: f64, radius_y: f64) {
    clr_path(cr);
    let _ = cr.save();
    cr.translate(center_x, center_y);
    cr.scale(radius_x, radius_y);
    cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
    let _ = cr.restore();
}

fn fill_ellipse(
    cr: &cairo::Context,
    center_x: f64,
    center_y: f64,
    radius_x: f64,
    radius_y: f64,
    color: [f64; 4],
) {
    ellipse_path(cr, center_x, center_y, radius_x, radius_y);
    paint(cr, color);
    cr.fill().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVIEW_WIDTH: i32 = 126;
    const REVIEW_HEIGHT: i32 = 101;

    #[test]
    fn sample_key_tracks_every_cache_dimension() {
        let base = SampleKey::new(RedactionMode::Faces, false, 126, 101, 1);
        assert_eq!(
            base,
            SampleKey::new(RedactionMode::Faces, false, 126, 101, 1)
        );
        assert_ne!(
            base,
            SampleKey::new(RedactionMode::Faces, true, 126, 101, 1)
        );
        assert_ne!(
            base,
            SampleKey::new(RedactionMode::PrivateText, false, 126, 101, 1)
        );
        assert_ne!(
            base,
            SampleKey::new(RedactionMode::Faces, false, 127, 101, 1)
        );
        assert_ne!(
            base,
            SampleKey::new(RedactionMode::Faces, false, 126, 102, 1)
        );
        assert_ne!(
            base,
            SampleKey::new(RedactionMode::Faces, false, 126, 101, 2)
        );
        // A zero scale still becomes a usable key instead of collapsing.
        assert_eq!(
            SampleKey::new(RedactionMode::Faces, false, 126, 101, 0).scale,
            1
        );
    }

    #[test]
    fn face_mosaic_covers_the_face_and_stays_chunky() {
        let area = tile_rect(126.0, 101.0);
        let face = portrait_face_rect(area);
        assert!(face.x > area.x && face.right() < area.right());
        assert!(face.y > area.y && face.bottom() < area.bottom());
        assert!(face.width > area.width * 0.45);
        assert!(face.height > area.height * 0.50);
        assert!((9.0..=11.0).contains(&MOSAIC_BLOCK));
        // Seven or so blocks across keeps the patch coarse but readable.
        assert!(face.width / MOSAIC_BLOCK >= 6.0);
    }

    #[test]
    fn mask_sits_over_the_paragraph_and_leaves_room_for_handles() {
        let (width, height) = (126.0, 101.0);
        let rect = mask_rect(width, height);
        assert!(rect.x > 8.0);
        assert!(rect.right() < width - 8.0);
        assert!(rect.y > 8.0);
        assert!(rect.bottom() < height - 8.0);
        assert!(rect.width > 30.0 && rect.height > 20.0);
        // Big enough for the mosaic to read, small enough to leave the
        // paragraph visible around it.
        assert!(rect.width < width * 0.6);
        assert!(rect.height < height * 0.5);
    }

    #[test]
    fn chips_bleed_off_the_right_edge_and_float_over_the_avatar() {
        let (width, height) = (126.0, 101.0);
        let [top, bottom] = chip_rects(width, height);
        assert!(top.right() > width);
        assert!(bottom.right() > width);
        assert!(top.y < bottom.y);
        assert!(bottom.bottom() <= height);
        assert!(top.y > 0.0);
        let avatar = avatar_rect(width, height);
        assert!(top.x < avatar.right());
        assert!(top.x > avatar.x);
        assert!(avatar.x < 0.0);
    }

    #[test]
    fn private_card_is_angled_and_bleeds_off_the_right_and_bottom() {
        let (width, height) = (126.0, 101.0);
        let card = private_card_geometry(width, height);
        assert!((CARD_ANGLE - (-4.0_f64).to_radians()).abs() < 1e-9);
        assert!(card.anchor_x >= 0.0 && card.anchor_x < width * 0.1);
        assert!(card.anchor_y <= 0.0 && card.anchor_y > -height * 0.1);
        assert!(card.anchor_x + card.card_width > width * 1.4);
        assert!(card.anchor_y + card.card_height > height * 1.25);
        assert!(card.card_width > card.card_height);
        assert!(card.margin > 0.0);
    }

    #[test]
    fn blur_amount_grows_with_scale_and_stays_in_range() {
        let one_x = blur_amount_for_radius(2.0, 1.0);
        let two_x = blur_amount_for_radius(2.0, 2.0);
        assert!(two_x > one_x);
        for (radius, scale) in [(0.0, 1.0), (2.6, 1.0), (2.6, 2.0), (100.0, 4.0)] {
            let amount = blur_amount_for_radius(radius, scale);
            assert!((0.0..=25.0).contains(&amount));
        }
    }

    #[test]
    #[ignore = "writes the review PNGs and both 2x2 grid composites under the apexshot-redact temp directory"]
    fn write_sample_pngs_for_review() {
        let directory = std::env::temp_dir().join("apexshot-redact").join("cards");
        std::fs::create_dir_all(&directory).expect("create the review directory");
        let directory = directory.display().to_string();

        for (light, theme) in [(false, "dark"), (true, "light")] {
            for mode in RedactionMode::ALL {
                let surface = render_sample_surface(mode, light, REVIEW_WIDTH, REVIEW_HEIGHT, 2.0)
                    .expect("render a sample surface");
                let path = format!("{directory}/{}-{theme}.png", mode.slug());
                save_surface_png(&surface, &path);
            }
            write_grid_png(light, &directory);
        }
    }

    fn save_surface_png(surface: &cairo::ImageSurface, path: &str) {
        surface.flush();
        let (width, height) = (surface.width(), surface.height());
        // Copy through a fresh surface so the shared one never needs unique access.
        let mut copy = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height)
            .expect("create the copy surface");
        {
            let cr = cairo::Context::new(&copy).expect("copy context");
            cr.set_source_surface(surface, 0.0, 0.0)
                .expect("copy source");
            cr.paint().expect("copy paint");
        }
        copy.flush();
        let stride = copy.stride() as usize;
        let image = {
            let data = copy.data().expect("read the sample surface");
            cairo_argb_to_rgba_image(width as u32, height as u32, stride, &data)
        };
        image.save(path).expect("write the PNG");
    }

    /// The 2x2 grid as the sidebar would show it: rounded tiles, captions
    /// below them, the same column and row gaps as the GTK grid.
    fn write_grid_png(light: bool, directory: &str) {
        let scale = 2.0;
        let tile_w = f64::from(REVIEW_WIDTH);
        let tile_h = f64::from(REVIEW_HEIGHT);
        let pad = 14.0;
        let column_gap = 8.0;
        let caption_gap = 6.0;
        let row_gap = 12.0;
        let total_w = pad * 2.0 + tile_w * 2.0 + column_gap;
        let row_height = tile_h + caption_gap + 18.0 + row_gap;
        let total_h = pad * 2.0 + row_height * 2.0 - row_gap;

        let surface = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            (total_w * scale) as i32,
            (total_h * scale) as i32,
        )
        .expect("create the review grid surface");

        {
            let cr = cairo::Context::new(&surface).expect("draw the review grid");
            cr.scale(scale, scale);
            let background = if light {
                [0.941, 0.945, 0.957, 1.0]
            } else {
                [0.067, 0.067, 0.067, 1.0]
            };
            fill_rect(
                &cr,
                LayoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: total_w,
                    height: total_h,
                },
                background,
            );

            let pango_context = pangocairo::functions::create_context(&cr);
            set_font_options(&pango_context);
            let caption_color = if light {
                [0.11, 0.13, 0.16, 0.62]
            } else {
                [1.0, 1.0, 1.0, 0.62]
            };

            for (index, mode) in RedactionMode::ALL.iter().copied().enumerate() {
                let x = pad + (index % 2) as f64 * (tile_w + column_gap);
                let y = pad + (index / 2) as f64 * row_height;
                let sample = render_sample_surface(mode, light, REVIEW_WIDTH, REVIEW_HEIGHT, scale)
                    .expect("render a grid sample");

                let _ = cr.save();
                clr_path(&cr);
                rounded_rect(
                    &cr,
                    LayoutRect {
                        x,
                        y,
                        width: tile_w,
                        height: tile_h,
                    },
                    TILE_RADIUS,
                );
                cr.clip();
                clr_path(&cr);
                cr.translate(x, y);
                cr.scale(1.0 / scale, 1.0 / scale);
                if cr.set_source_surface(&sample, 0.0, 0.0).is_ok() {
                    cr.source().set_filter(cairo::Filter::Good);
                    cr.paint().ok();
                }
                let _ = cr.restore();

                let caption =
                    base_layout(&pango_context, mode.caption(), 12.0, pango::Weight::Medium);
                let (caption_width, _) = layout_size(&caption);
                draw_layout(
                    &cr,
                    &caption,
                    x + (tile_w - caption_width) * 0.5,
                    y + tile_h + caption_gap,
                    caption_color,
                );
            }
        }
        surface.flush();

        let path = format!(
            "{directory}/grid-{}.png",
            if light { "light" } else { "dark" }
        );
        save_surface_png(&surface, &path);
    }
}
