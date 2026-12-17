//! The camera panel's Enter/Exit animation gallery.
//!
//! The gallery is a single column of previews for the project-wide edge
//! effects. Each preview paints a cached card snapshot through the same
//! effect routine the compositor uses, so a hover shows the real motion
//! without touching the project.

use gtk4::cairo::{Context, Format, ImageSurface};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    gdk, Box as GtkBox, DrawingArea, EventControllerMotion, Label, Orientation, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::capture::editor::window::motion_render::{
    draw_frozen_card, motion_canvas, motion_source_size, paint_edge_animation, MotionStage,
};
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionAppearance, MotionEdgeAnimation, MotionFrame, MotionTextAnimation as Glyph,
    MotionTransform,
};

use super::super::{MotionRuntime, MotionSession, Redraw};

/// Preview card pixels. One surface is shared by every tile so hovering or
/// selecting never rebuilds the screenshot for each preview.
const SNAPSHOT_WIDTH: i32 = 320;
const SNAPSHOT_HEIGHT: i32 = 180;
const GLYPH_Y_OFFSET: f64 = -9.0;
const HOVER_MS: u64 = 900;
const HOVER_SECONDS: f64 = HOVER_MS as f64 / 1000.0;
const TICK_MS: u64 = 33;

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
    last_sync: Rc<Cell<Option<(bool, MotionEdgeAnimation, u64)>>>,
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
            let compact = effect == MotionEdgeAnimation::None;
            let (button, area, label) = crate::capture::editor::window::font_previews::effect_tile(
                &t(effect_label(effect)),
                compact,
            );
            if !compact {
                area.set_draw_func({
                    let thumbnail = thumbnail.clone();
                    move |area, cr, width, height| thumbnail.paint(area, cr, width, height)
                });
                install_hover(&button, effect, &thumbnail, &area, &label);
                previews.push(area);
            }
            if let Some(first) = &group {
                button.set_group(Some(first));
            } else {
                group = Some(button.clone());
            }
            root.append(&button);
            tiles.push((effect, button));
        }

        Self {
            root,
            heading,
            tiles: Rc::new(tiles),
            previews: Rc::new(previews),
            runtime,
            exit,
            selected,
            last_sync: Rc::new(Cell::new(None)),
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
                {
                    let mut runtime = runtime.borrow_mut();
                    let current = if is_exit {
                        runtime.motion.exit_animation
                    } else {
                        runtime.motion.enter_animation
                    };
                    if current != effect {
                        runtime.begin_motion_command();
                        if is_exit {
                            runtime.motion.exit_animation = effect;
                        } else {
                            runtime.motion.enter_animation = effect;
                        }
                    }
                    super::preview_edge(&mut runtime, is_exit);
                }
                button.set_active(true);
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
        let key = Some((exit, active, self.runtime.borrow().preview_content_gen));
        if self.last_sync.replace(key) == key {
            return;
        }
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

fn effect_glyph(effect: MotionEdgeAnimation) -> Glyph {
    // Use the same visual vocabulary in both animation pickers, without
    // coupling the camera's playback or persisted effects to text.
    match effect {
        MotionEdgeAnimation::None => Glyph::None,
        MotionEdgeAnimation::Fade => Glyph::Fade,
        MotionEdgeAnimation::Focus => Glyph::Focus,
        MotionEdgeAnimation::ZoomIn => Glyph::ZoomIn,
        MotionEdgeAnimation::ZoomOut => Glyph::ZoomOut,
        MotionEdgeAnimation::Left => Glyph::SlideFromRight,
        MotionEdgeAnimation::Right => Glyph::SlideFromLeft,
        MotionEdgeAnimation::Top => Glyph::FadeUp,
        MotionEdgeAnimation::Bottom => Glyph::FadeDown,
        MotionEdgeAnimation::Rise => Glyph::Lift,
        MotionEdgeAnimation::Drop => Glyph::Sink,
        MotionEdgeAnimation::Pop => Glyph::Pop,
        MotionEdgeAnimation::Emerge => Glyph::Twinkle,
        MotionEdgeAnimation::Reveal => Glyph::Reveal,
    }
}

fn paint_glyph(
    cr: &Context,
    effect: MotionEdgeAnimation,
    width: f64,
    height: f64,
    color: gdk::RGBA,
) {
    let size = (height * 0.22).clamp(18.0, 26.0);
    crate::capture::editor::window::font_previews::paint_text_effect_glyph(
        cr,
        effect_glyph(effect),
        width / 2.0,
        height / 2.0 + GLYPH_Y_OFFSET,
        size,
        color,
    );
}

/// Paint one effect's glyph at any small icon size (the sidebar rows).
pub(super) fn paint_effect_glyph(
    cr: &Context,
    effect: MotionEdgeAnimation,
    width: f64,
    height: f64,
    color: gdk::RGBA,
) {
    crate::capture::editor::window::font_previews::paint_text_effect_glyph(
        cr,
        effect_glyph(effect),
        width / 2.0,
        height / 2.0,
        16.0,
        color,
    );
}
