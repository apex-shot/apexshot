//! The camera panel's Enter/Exit animation gallery.
//!
//! The gallery is a single column of previews for the project-wide edge
//! effects. Each preview paints a cached card snapshot through the same
//! effect routine the compositor uses, so a hover shows the real motion
//! without touching the project.

use gtk4::cairo::{Context, Format, ImageSurface, LineCap, LineJoin};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    gdk, Box as GtkBox, DrawingArea, EventControllerMotion, Image, Label, Orientation, Overlay,
    ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::capture::editor::window::motion_render::{
    draw_frozen_card, motion_canvas, motion_source_size, paint_edge_animation, MotionStage,
};
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionAppearance, MotionEdgeAnimation, MotionFrame, MotionTransform,
};

use super::super::{MotionRuntime, MotionSession, Redraw};

/// Preview card pixels. One surface is shared by every tile so hovering or
/// selecting never rebuilds the screenshot for each preview.
const SNAPSHOT_WIDTH: i32 = 320;
const SNAPSHOT_HEIGHT: i32 = 180;
/// 16:9 at the narrow left panel's width.
const CARD_HEIGHT: i32 = 126;
/// The label sits below the glyph, both centered in the card.
const LABEL_TOP: i32 = 38;
const GLYPH_Y_OFFSET: f64 = -9.0;
const HOVER_MS: u64 = 900;
const HOVER_SECONDS: f64 = HOVER_MS as f64 / 1000.0;
const TICK_MS: u64 = 33;

/// Every tile shape carries this class, so the sheet can ring the selected
/// effect with the same treatment whether it is the compact None row or a
/// full preview.
const TILE_CLASS: &str = "editor-motion-effect-tile";
const CHECK_CLASS: &str = "editor-motion-effect-check";

/// Every effect in the order the gallery lists them.
const EFFECTS: [MotionEdgeAnimation; 14] = [
    MotionEdgeAnimation::None,
    MotionEdgeAnimation::Fade,
    MotionEdgeAnimation::Focus,
    MotionEdgeAnimation::ZoomIn,
    MotionEdgeAnimation::ZoomOut,
    MotionEdgeAnimation::Left,
    MotionEdgeAnimation::Right,
    MotionEdgeAnimation::Top,
    MotionEdgeAnimation::Bottom,
    MotionEdgeAnimation::Rise,
    MotionEdgeAnimation::Drop,
    MotionEdgeAnimation::Pop,
    MotionEdgeAnimation::Emerge,
    MotionEdgeAnimation::Reveal,
];

/// The cache key of one snapshot: a new card, appearance, frame or sampled
/// pose all invalidate it.
#[derive(PartialEq)]
struct SnapshotKey {
    revision: u64,
    exit: bool,
    pose: MotionTransform,
    appearance: MotionAppearance,
    frame: MotionFrame,
}

struct CachedSnapshot {
    key: SnapshotKey,
    surface: ImageSurface,
}

/// The one card snapshot shared by the gallery's tiles.
#[derive(Clone)]
struct SnapshotCache {
    runtime: Rc<RefCell<MotionRuntime>>,
    exit: Rc<Cell<bool>>,
    cached: Rc<RefCell<Option<CachedSnapshot>>>,
}

impl SnapshotCache {
    fn surface(&self) -> Option<ImageSurface> {
        let exit = self.exit.get();
        let runtime = self.runtime.try_borrow().ok()?;
        let preview = runtime.card_preview.as_ref();
        let card = preview.or(runtime.card.as_ref())?;
        let scale = if preview.is_some() {
            runtime.card_scale
        } else {
            1.0
        };
        let (source_w, source_h) = motion_source_size(card, scale);
        let pose = runtime
            .motion
            .sample(if exit { runtime.motion.duration } else { 0.0 });
        if let Some(cached) = self.cached.borrow().as_ref() {
            let key = &cached.key;
            if key.revision == runtime.card_revision
                && key.exit == exit
                && key.pose == pose
                && key.appearance == runtime.motion.appearance
                && key.frame == runtime.motion.frame
            {
                return Some(cached.surface.clone());
            }
        }
        let surface = ImageSurface::create(Format::ARgb32, SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT).ok()?;
        let cr = Context::new(&surface).ok()?;
        let composition = motion_canvas(
            source_w,
            source_h,
            &runtime.motion.appearance,
            &runtime.motion.frame,
        );
        draw_frozen_card(
            &cr,
            card,
            composition,
            MotionStage::output(f64::from(SNAPSHOT_WIDTH), f64::from(SNAPSHOT_HEIGHT)),
            pose,
            &runtime.motion.appearance,
        );
        *self.cached.borrow_mut() = Some(CachedSnapshot {
            key: SnapshotKey {
                revision: runtime.card_revision,
                exit,
                pose,
                appearance: runtime.motion.appearance.clone(),
                frame: runtime.motion.frame.clone(),
            },
            surface: surface.clone(),
        });
        Some(surface)
    }
}

/// Everything a tile's draw callback needs. It holds no widget, so the
/// callback cannot keep the tile alive.
#[derive(Clone)]
struct Thumbnail {
    effect: MotionEdgeAnimation,
    exit: Rc<Cell<bool>>,
    selected: Rc<Cell<MotionEdgeAnimation>>,
    hover: Rc<Cell<Option<Instant>>>,
    snapshot: SnapshotCache,
}

impl Thumbnail {
    fn paint(&self, widget: &DrawingArea, cr: &Context, width: i32, height: i32) {
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));
        if let Some(surface) = self.snapshot.surface() {
            if let Some(start) = self.hover.get() {
                let progress = (start.elapsed().as_secs_f64() / HOVER_SECONDS).min(1.0);
                paint_edge_animation(
                    cr,
                    MotionStage::output(w, h),
                    self.effect,
                    self.exit.get(),
                    progress,
                    || paint_snapshot(cr, &surface, w, h, 1.0),
                );
                return;
            }
            let opacity = if self.selected.get() == self.effect {
                0.35
            } else {
                0.14
            };
            paint_snapshot(cr, &surface, w, h, opacity);
        }
        paint_glyph(cr, self.effect, w, h, widget.color());
    }
}

#[derive(Clone)]
pub(super) struct EdgeGallery {
    root: GtkBox,
    heading: Label,
    tiles: Rc<Vec<(MotionEdgeAnimation, ToggleButton)>>,
    previews: Rc<Vec<DrawingArea>>,
    runtime: Rc<RefCell<MotionRuntime>>,
    exit: Rc<Cell<bool>>,
    selected: Rc<Cell<MotionEdgeAnimation>>,
}

impl EdgeGallery {
    pub(super) fn new(session: &MotionSession) -> Self {
        let runtime = session.runtime.clone();
        let exit = Rc::new(Cell::new(false));
        let selected = Rc::new(Cell::new(MotionEdgeAnimation::None));
        let snapshot = SnapshotCache {
            runtime: runtime.clone(),
            exit: exit.clone(),
            cached: Rc::new(RefCell::new(None)),
        };

        let heading = Label::new(Some(&t("Enter Animations")));
        heading.set_xalign(0.0);
        heading.add_css_class("editor-inspector-title");

        // The camera panel already carries the inspector shell's padding.
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_hexpand(true);
        root.append(&heading);

        let mut tiles = Vec::with_capacity(EFFECTS.len());
        let mut previews = Vec::with_capacity(EFFECTS.len());
        let mut group: Option<ToggleButton> = None;
        for effect in EFFECTS {
            let thumbnail = Thumbnail {
                effect,
                exit: exit.clone(),
                selected: selected.clone(),
                hover: Rc::new(Cell::new(None)),
                snapshot: snapshot.clone(),
            };
            let (button, area, label, check) = if effect == MotionEdgeAnimation::None {
                compact_tile(effect, &thumbnail)
            } else {
                edge_tile(effect, &thumbnail)
            };
            if let Some(first) = &group {
                button.set_group(Some(first));
            } else {
                group = Some(button.clone());
            }
            button
                .bind_property("active", &check, "visible")
                .sync_create()
                .build();
            install_hover(&button, effect, &thumbnail, &area, &label);
            root.append(&button);
            tiles.push((effect, button));
            previews.push(area);
        }

        Self {
            root,
            heading,
            tiles: Rc::new(tiles),
            previews: Rc::new(previews),
            runtime,
            exit,
            selected,
        }
    }

    pub(super) fn widget(&self) -> GtkBox {
        self.root.clone()
    }

    pub(super) fn install(&self, redraw: Redraw) {
        // Weak previews: a click handler must not keep every tile alive.
        let previews = Rc::new(
            self.previews
                .iter()
                .map(|preview| preview.downgrade())
                .collect::<Vec<_>>(),
        );
        for (effect, button) in self.tiles.iter() {
            let effect = *effect;
            let runtime = self.runtime.clone();
            let exit = self.exit.clone();
            let selected = self.selected.clone();
            let previews = previews.clone();
            let redraw = Rc::downgrade(&redraw);
            button.connect_clicked(move |button| {
                let is_exit = exit.get();
                let changed = {
                    let mut runtime = runtime.borrow_mut();
                    let current = if is_exit {
                        runtime.motion.exit_animation
                    } else {
                        runtime.motion.enter_animation
                    };
                    if current == effect {
                        false
                    } else {
                        runtime.begin_motion_command();
                        if is_exit {
                            runtime.motion.exit_animation = effect;
                        } else {
                            runtime.motion.enter_animation = effect;
                        }
                        true
                    }
                };
                if !changed {
                    button.set_active(true);
                    return;
                }
                selected.set(effect);
                for preview in previews.iter().filter_map(|preview| preview.upgrade()) {
                    preview.queue_draw();
                }
                if let Some(redraw) = redraw.upgrade() {
                    redraw();
                }
            });
        }
    }

    pub(super) fn sync(&self, exit: bool, active: MotionEdgeAnimation) {
        self.exit.set(exit);
        self.selected.set(active);
        self.heading.set_label(&t(if exit {
            "Exit Animations"
        } else {
            "Enter Animations"
        }));
        for (effect, button) in self.tiles.iter() {
            button.set_active(*effect == active);
        }
        for preview in self.previews.iter() {
            preview.queue_draw();
        }
    }
}

/// A small foreground checkmark pinned to a tile's top-right corner. It is an
/// overlay child, so it neither contributes to the tile's measured size nor
/// takes pointer input, and it stays hidden until its effect is selected.
fn check_icon() -> Image {
    let check =
        Image::from_icon_name(crate::capture::editor::window::icon_names::custom::CHECK_SYMBOLIC);
    check.add_css_class(CHECK_CLASS);
    check.set_pixel_size(12);
    check.set_halign(gtk4::Align::End);
    check.set_valign(gtk4::Align::Start);
    check.set_margin_top(6);
    check.set_margin_end(6);
    check.set_can_target(false);
    check.set_visible(false);
    check
}

/// A compact full-width None row: the glyph and its label sit side by side.
fn compact_tile(
    effect: MotionEdgeAnimation,
    thumbnail: &Thumbnail,
) -> (ToggleButton, DrawingArea, Label, Image) {
    let name = t(effect_label(effect));
    let glyph = DrawingArea::new();
    glyph.set_content_width(18);
    glyph.set_content_height(18);
    glyph.set_halign(gtk4::Align::Center);
    glyph.set_valign(gtk4::Align::Center);
    glyph.set_can_target(false);
    glyph.set_draw_func({
        let thumbnail = thumbnail.clone();
        move |area, cr, width, height| {
            let w = f64::from(width.max(1));
            let h = f64::from(height.max(1));
            paint_glyph_centered(
                cr,
                thumbnail.effect,
                w / 2.0,
                h / 2.0,
                h.min(w),
                area.color(),
            );
        }
    });
    let label = Label::new(Some(&name));
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.set_halign(gtk4::Align::Center);
    row.append(&glyph);
    row.append(&label);
    let overlay = Overlay::new();
    overlay.set_child(Some(&row));
    let check = check_icon();
    overlay.add_overlay(&check);
    let button = ToggleButton::new();
    button.add_css_class("editor-secondary-tab");
    button.add_css_class(TILE_CLASS);
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_child(Some(&overlay));
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    (button, glyph, label, check)
}

/// One full preview tile: a 16:9 card with the glyph, and its label centered
/// below. The label is an overlay so hiding it on hover cannot resize the
/// tile.
fn edge_tile(
    effect: MotionEdgeAnimation,
    thumbnail: &Thumbnail,
) -> (ToggleButton, DrawingArea, Label, Image) {
    let name = t(effect_label(effect));
    let area = DrawingArea::new();
    area.set_hexpand(true);
    area.set_content_height(CARD_HEIGHT);
    area.set_can_target(false);
    area.set_draw_func({
        let thumbnail = thumbnail.clone();
        move |area, cr, width, height| thumbnail.paint(area, cr, width, height)
    });
    let label = Label::new(Some(&name));
    label.add_css_class("editor-font-preview-effect-label");
    label.set_halign(gtk4::Align::Center);
    label.set_margin_top(LABEL_TOP);
    label.set_single_line_mode(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let overlay = Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&label);
    let check = check_icon();
    overlay.add_overlay(&check);
    let button = ToggleButton::new();
    button.add_css_class("editor-font-preview-tile");
    button.add_css_class(TILE_CLASS);
    button.set_hexpand(true);
    button.set_child(Some(&overlay));
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    (button, area, label, check)
}

/// Hover paints only this tile, hides its label, and stops as soon as the
/// pointer leaves or the tile is unmapped.
fn install_hover(
    button: &ToggleButton,
    effect: MotionEdgeAnimation,
    thumbnail: &Thumbnail,
    area: &DrawingArea,
    label: &Label,
) {
    let pointer = EventControllerMotion::new();
    pointer.connect_enter({
        let hover = thumbnail.hover.clone();
        let area = area.downgrade();
        let label = label.downgrade();
        move |_, _, _| {
            if effect == MotionEdgeAnimation::None {
                return;
            }
            let start = Instant::now();
            hover.set(Some(start));
            if let Some(label) = label.upgrade() {
                label.set_visible(false);
            }
            let Some(area) = area.upgrade() else {
                return;
            };
            area.queue_draw();
            let tick = area.downgrade();
            let hover = hover.clone();
            let label = label.clone();
            glib::timeout_add_local(Duration::from_millis(TICK_MS), move || {
                let Some(area) = tick.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if hover.get() != Some(start) || !area.is_mapped() {
                    return glib::ControlFlow::Break;
                }
                if start.elapsed() >= Duration::from_millis(HOVER_MS) {
                    hover.set(None);
                    if let Some(label) = label.upgrade() {
                        label.set_visible(true);
                    }
                    area.queue_draw();
                    glib::ControlFlow::Break
                } else {
                    area.queue_draw();
                    glib::ControlFlow::Continue
                }
            });
        }
    });
    pointer.connect_leave({
        let hover = thumbnail.hover.clone();
        let area = area.downgrade();
        let label = label.downgrade();
        move |_| {
            hover.set(None);
            if let Some(label) = label.upgrade() {
                label.set_visible(true);
            }
            if let Some(area) = area.upgrade() {
                area.queue_draw();
            }
        }
    });
    button.add_controller(pointer);
    button.connect_unmap({
        let hover = thumbnail.hover.clone();
        let area = area.downgrade();
        let label = label.downgrade();
        move |_| {
            hover.set(None);
            if let Some(label) = label.upgrade() {
                label.set_visible(true);
            }
            if let Some(area) = area.upgrade() {
                area.queue_draw();
            }
        }
    });
}

pub(super) fn effect_label(effect: MotionEdgeAnimation) -> &'static str {
    match effect {
        MotionEdgeAnimation::None => "None",
        MotionEdgeAnimation::Fade => "Fade",
        MotionEdgeAnimation::Focus => "Focus",
        MotionEdgeAnimation::ZoomIn => "Zoom In",
        MotionEdgeAnimation::ZoomOut => "Zoom Out",
        MotionEdgeAnimation::Left => "Left",
        MotionEdgeAnimation::Right => "Right",
        MotionEdgeAnimation::Top => "Top",
        MotionEdgeAnimation::Bottom => "Bottom",
        MotionEdgeAnimation::Rise => "Rise",
        MotionEdgeAnimation::Drop => "Drop",
        MotionEdgeAnimation::Pop => "Pop",
        MotionEdgeAnimation::Emerge => "Emerge",
        MotionEdgeAnimation::Reveal => "Reveal",
    }
}

fn paint_snapshot(cr: &Context, surface: &ImageSurface, width: f64, height: f64, opacity: f64) {
    let _ = cr.save();
    let scale = (width / f64::from(SNAPSHOT_WIDTH)).min(height / f64::from(SNAPSHOT_HEIGHT));
    cr.translate(
        (width - scale * f64::from(SNAPSHOT_WIDTH)) / 2.0,
        (height - scale * f64::from(SNAPSHOT_HEIGHT)) / 2.0,
    );
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint_with_alpha(opacity);
    let _ = cr.restore();
}

fn paint_glyph(
    cr: &Context,
    effect: MotionEdgeAnimation,
    width: f64,
    height: f64,
    color: gdk::RGBA,
) {
    let size = (height * 0.22).clamp(18.0, 26.0);
    paint_glyph_centered(
        cr,
        effect,
        width / 2.0,
        height / 2.0 + GLYPH_Y_OFFSET,
        size,
        color,
    );
}

pub(super) fn paint_glyph_centered(
    cr: &Context,
    effect: MotionEdgeAnimation,
    cx: f64,
    cy: f64,
    size: f64,
    color: gdk::RGBA,
) {
    set_source(cr, color, 1.0);
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.scale(size / 24.0, size / 24.0);
    cr.translate(-12.0, -12.0);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    match effect {
        MotionEdgeAnimation::None => {
            cr.arc(12.0, 12.0, 8.5, 0.0, TAU);
            cr.move_to(6.0, 6.0);
            cr.line_to(18.0, 18.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Fade => {
            cr.rectangle(4.5, 5.5, 15.0, 13.0);
            let _ = cr.stroke();
            set_source(cr, color, 0.45);
            cr.rectangle(8.0, 8.0, 8.0, 8.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Focus => {
            cr.move_to(3.5, 9.0);
            cr.line_to(3.5, 3.5);
            cr.line_to(9.0, 3.5);
            cr.move_to(15.0, 3.5);
            cr.line_to(20.5, 3.5);
            cr.line_to(20.5, 9.0);
            cr.move_to(20.5, 15.0);
            cr.line_to(20.5, 20.5);
            cr.line_to(15.0, 20.5);
            cr.move_to(9.0, 20.5);
            cr.line_to(3.5, 20.5);
            cr.line_to(3.5, 15.0);
            cr.new_sub_path();
            cr.arc(12.0, 12.0, 2.2, 0.0, TAU);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::ZoomIn | MotionEdgeAnimation::ZoomOut => {
            cr.arc(10.5, 10.5, 6.2, 0.0, TAU);
            cr.move_to(15.0, 15.0);
            cr.line_to(20.2, 20.2);
            cr.move_to(7.5, 10.5);
            cr.line_to(13.5, 10.5);
            if effect == MotionEdgeAnimation::ZoomIn {
                cr.move_to(10.5, 7.5);
                cr.line_to(10.5, 13.5);
            }
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Left => {
            arrow(cr, 20.0, 12.0, 4.0, 12.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Right => {
            arrow(cr, 4.0, 12.0, 20.0, 12.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Top => {
            arrow(cr, 12.0, 20.0, 12.0, 4.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Bottom => {
            arrow(cr, 12.0, 4.0, 12.0, 20.0);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Rise => {
            cr.arc(12.0, 12.0, 8.5, 0.0, TAU);
            arrow(cr, 12.0, 17.0, 12.0, 7.5);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Drop => {
            cr.arc(12.0, 12.0, 8.5, 0.0, TAU);
            arrow(cr, 12.0, 7.0, 12.0, 16.5);
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Pop => {
            cr.arc(12.0, 12.0, 3.4, 0.0, TAU);
            for ray in 0..8 {
                let angle = f64::from(ray) * TAU / 8.0;
                cr.move_to(12.0 + angle.cos() * 6.2, 12.0 + angle.sin() * 6.2);
                cr.line_to(12.0 + angle.cos() * 9.2, 12.0 + angle.sin() * 9.2);
            }
            let _ = cr.stroke();
        }
        MotionEdgeAnimation::Emerge => {
            let star = [
                (12.0, 2.5),
                (14.0, 10.0),
                (21.5, 12.0),
                (14.0, 14.0),
                (12.0, 21.5),
                (10.0, 14.0),
                (2.5, 12.0),
                (10.0, 10.0),
            ];
            cr.move_to(star[0].0, star[0].1);
            for point in &star[1..] {
                cr.line_to(point.0, point.1);
            }
            cr.close_path();
            let _ = cr.fill();
        }
        MotionEdgeAnimation::Reveal => {
            cr.move_to(3.0, 12.0);
            cr.curve_to(7.0, 5.5, 17.0, 5.5, 21.0, 12.0);
            cr.curve_to(17.0, 18.5, 7.0, 18.5, 3.0, 12.0);
            cr.close_path();
            cr.new_sub_path();
            cr.arc(12.0, 12.0, 2.6, 0.0, TAU);
            let _ = cr.stroke();
            cr.arc(12.0, 12.0, 1.0, 0.0, TAU);
            let _ = cr.fill();
        }
    }
    let _ = cr.restore();
}

fn set_source(cr: &Context, color: gdk::RGBA, alpha: f64) {
    cr.set_source_rgba(
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
        f64::from(color.alpha()) * alpha,
    );
}

fn arrow(cr: &Context, x1: f64, y1: f64, x2: f64, y2: f64) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let length = dx.hypot(dy).max(f64::EPSILON);
    let (ux, uy) = (dx / length, dy / length);
    let (px, py) = (-uy, ux);
    cr.move_to(x1, y1);
    cr.line_to(x2, y2);
    cr.move_to(x2 - ux * 4.2 + px * 3.2, y2 - uy * 4.2 + py * 3.2);
    cr.line_to(x2, y2);
    cr.line_to(x2 - ux * 4.2 - px * 3.2, y2 - uy * 4.2 - py * 3.2);
}
