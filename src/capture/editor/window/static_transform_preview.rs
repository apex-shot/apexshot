//! The Transform page's live preview card and its layout tiles.
//!
//! The pad and layout presets share one bounded annotated texture and scene
//! background. GTK retains the painted tiles until the document changes.

use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use cairo::{Context, Format, ImageSurface};
use gtk4::{prelude::*, Button, DrawingArea, GestureDrag};
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::canvas_render::{draw_committed_annotations, static_card_base_surface, StaticCardBase};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::state::EditorState;
use crate::capture::editor::studio_watermark::ScreenRect;
use crate::capture::editor::types::AnnotationAction;
use crate::i18n::t;
use crate::recording::editor::model::{MotionAppearance, MotionBackgroundFillType};

use super::motion_mode::{motion_settings_section, preview_time, MotionRuntime, MotionSession};
use super::motion_render;

/// Which control the preview card drives: dragging moves the zoom
/// viewport in Zoom mode and tilts the card in Tilt mode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::capture::editor) enum TransformMode {
    Zoom,
    Tilt,
}

impl TransformMode {
    pub(in crate::capture::editor) fn label(self) -> &'static str {
        match self {
            Self::Zoom => "Zoom",
            Self::Tilt => "Tilt",
        }
    }
}

/// A named camera pose a layout tile applies.
pub(in crate::capture::editor) struct TransformLayout {
    pub(in crate::capture::editor) label: &'static str,
    yaw: f64,
    pitch: f64,
    roll: f64,
}

impl TransformLayout {
    pub(in crate::capture::editor) fn pose(&self) -> StaticImageTransform {
        StaticImageTransform {
            yaw: self.yaw,
            pitch: self.pitch,
            roll: self.roll,
            ..StaticImageTransform::default()
        }
    }
}

pub(in crate::capture::editor) const TRANSFORM_LAYOUTS: [TransformLayout; 8] = [
    TransformLayout {
        label: "Lean left",
        yaw: -15.0,
        pitch: -5.0,
        roll: -7.0,
    },
    TransformLayout {
        label: "Lean right",
        yaw: 15.0,
        pitch: -5.0,
        roll: 7.0,
    },
    TransformLayout {
        label: "Tilt back left",
        yaw: 9.0,
        pitch: -19.0,
        roll: -6.0,
    },
    TransformLayout {
        label: "Tilt back",
        yaw: 0.0,
        pitch: -24.0,
        roll: 0.0,
    },
    TransformLayout {
        label: "Turn left",
        yaw: -20.0,
        pitch: 6.0,
        roll: -5.0,
    },
    TransformLayout {
        label: "Tilt forward",
        yaw: 0.0,
        pitch: 24.0,
        roll: 0.0,
    },
    TransformLayout {
        label: "Turn right",
        yaw: 21.0,
        pitch: 4.0,
        roll: -6.0,
    },
    TransformLayout {
        label: "Diagonal",
        yaw: 21.0,
        pitch: -23.0,
        roll: 16.0,
    },
];

#[derive(Clone)]
pub(super) struct CardTexture {
    runtime: Rc<RefCell<MotionRuntime>>,
    motion: bool,
    card: Rc<RefCell<Option<SidebarCard>>>,
    base: Rc<RefCell<Option<StaticCardBase>>>,
    background: Rc<RefCell<Option<(u64, MotionAppearance, i32, i32, ImageSurface)>>>,
    pose: Rc<Cell<StaticImageTransform>>,
    custom_pose: Rc<Cell<StaticImageTransform>>,
    tiles: Rc<RefCell<Vec<LayoutTile>>>,
}

struct LayoutTile {
    area: gtk4::glib::WeakRef<DrawingArea>,
    button: gtk4::glib::WeakRef<Button>,
    preset: Option<StaticImageTransform>,
}

struct SidebarCard {
    revision: u64,
    actions: Vec<AnnotationAction>,
    surface: ImageSurface,
    scale: f64,
}

impl CardTexture {
    pub(super) fn new(session: &MotionSession, motion: bool) -> Self {
        Self {
            runtime: session.runtime.clone(),
            motion,
            card: Default::default(),
            base: Default::default(),
            background: Default::default(),
            pose: Default::default(),
            custom_pose: Default::default(),
            tiles: Default::default(),
        }
    }

    // One frame-clock observer for the whole visible panel. Freeze the
    // preset samples during playback so the strip never runs eight movies.
    fn watch(&self, pad: &DrawingArea, state: &Arc<Mutex<EditorState>>) {
        let texture = self.clone();
        let state = state.clone();
        let previous = Cell::new(None);
        let previous_pose = Cell::new(None);
        let appearance = RefCell::new(None);
        pad.add_tick_callback(move |pad, _| {
            let runtime = texture.runtime.borrow();
            // A live fill drag only repaints the preview, so the card and the
            // eight preset tiles keep the frame they show until it ends.
            if runtime.gradient_drag_active || (texture.motion && runtime.live_preview) {
                return gtk4::glib::ControlFlow::Continue;
            }
            let time = if texture.motion && !runtime.playing && !runtime.live_preview {
                Some(preview_time(&runtime))
            } else {
                None
            };
            let card_size = texture
                .card
                .borrow()
                .as_ref()
                .map(|card| motion_render::motion_source_size(&card.surface, card.scale));
            let width = texture
                .tiles
                .borrow()
                .first()
                .and_then(|tile| tile.area.upgrade())
                .map(|area| area.width())
                .filter(|width| *width > 0)
                .unwrap_or_else(|| pad.width());
            let key = (
                runtime.preview_content_gen,
                time,
                runtime.background_revision,
                runtime.motion.frame.effective_aspect(),
                card_size,
                width,
            );
            let mut changed = previous.replace(Some(key)) != Some(key);
            if appearance.borrow().as_ref() != Some(&runtime.motion.appearance) {
                appearance.replace(Some(runtime.motion.appearance.clone()));
                changed = true;
            }
            let stale = texture.card.borrow().as_ref().is_some_and(|card| {
                if texture.motion {
                    runtime.card_revision != card.revision
                } else {
                    let state = state.lock().unwrap();
                    // Leave thumbnails alone during a gesture. The first
                    // idle tick picks up the final geometry and any effects.
                    !state.select_effect_rebuild_pending
                        && gtk4::glib::monotonic_time() - state.last_effect_request_time_us
                            > 150_000
                        && state.drag_start.is_none()
                        && state.select_drag_anchor.is_none()
                        && state.arrow_control_dragging.is_none()
                        && !state.active_text_is_dragging
                        && (card.revision != state.working_image_revision
                            || card.actions != state.actions)
                }
            });
            if stale {
                texture.card.borrow_mut().take();
            }
            let pose = texture.pose.get();
            let pose_changed = previous_pose.replace(Some(pose)) != Some(pose);
            let refresh = changed || stale;
            if refresh {
                pad.queue_draw();
            }
            if refresh || pose_changed {
                let tiles = texture.tiles.borrow();
                let custom = !tiles.iter().any(|tile| tile.preset == Some(pose));
                if custom {
                    texture.custom_pose.set(pose);
                }
                // Only request height. A wide frame must never grow the inspector.
                let tile_height = card_size.filter(|_| refresh && width > 0).map(|(sw, sh)| {
                    let canvas = motion_render::motion_canvas(
                        sw,
                        sh,
                        &runtime.motion.appearance,
                        &runtime.motion.frame,
                    );
                    (f64::from(width) * canvas.canvas_height / canvas.canvas_width.max(1.0))
                        .round()
                        .max(1.0) as i32
                });
                for tile in tiles.iter() {
                    let Some(area) = tile.area.upgrade() else {
                        continue;
                    };
                    if let Some(height) = tile_height {
                        if area.content_height() != height {
                            area.set_content_height(height);
                        }
                    }
                    if refresh || (pose_changed && tile.preset.is_none()) {
                        area.queue_draw();
                    }
                    if pose_changed {
                        if let Some(button) = tile.button.upgrade() {
                            if tile.preset.map_or(custom, |preset| preset == pose) {
                                button.add_css_class("active-layout");
                            } else {
                                button.remove_css_class("active-layout");
                            }
                        }
                    }
                }
            }
            gtk4::glib::ControlFlow::Continue
        });
    }

    fn load_card(
        &self,
        state: &Arc<Mutex<EditorState>>,
        runtime: &MotionRuntime,
    ) -> Option<SidebarCard> {
        let (revision, actions, surface, scale) = if self.motion {
            let source = runtime.card.as_ref()?;
            let (surface, scale) = motion_render::scaled_card_texture(source, 640)
                .unwrap_or_else(|| (source.clone(), 1.0));
            (runtime.card_revision, Vec::new(), surface, scale)
        } else {
            let (revision, actions, image) = {
                let state = state.lock().unwrap();
                (
                    state.working_image_revision,
                    state.actions.clone(),
                    state.working_image.clone(),
                )
            };
            let base = static_card_base_surface(&self.base, &image, revision, 640, false)?;
            let surface =
                ImageSurface::create(Format::ARgb32, base.surface.width(), base.surface.height())
                    .ok()?;
            let cr = Context::new(&surface).ok()?;
            cr.set_source_surface(&base.surface, 0.0, 0.0).ok()?;
            cr.paint().ok()?;
            cr.scale(base.scale, base.scale);
            draw_committed_annotations(&cr, &actions, None);
            (revision, actions, surface, base.scale)
        };
        Some(SidebarCard {
            revision,
            actions,
            surface,
            scale,
        })
    }

    fn background(&self, runtime: &MotionRuntime, width: i32, height: i32) -> Option<ImageSurface> {
        if runtime.motion.appearance.background_fill_type == MotionBackgroundFillType::None {
            return None;
        }
        if let Some((generation, appearance, w, h, surface)) = self.background.borrow().as_ref() {
            if (*generation, *w, *h) == (runtime.background_revision, width, height)
                && super::motion_mode::same_backdrop_appearance(
                    appearance,
                    &runtime.motion.appearance,
                )
            {
                return Some(surface.clone());
            }
        }
        let surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
        let cr = Context::new(&surface).ok()?;
        motion_render::paint_scene_background(
            &cr,
            width,
            height,
            &runtime.motion,
            runtime.background_surface.as_ref(),
            false,
            None,
            1.0,
        );
        *self.background.borrow_mut() = Some((
            runtime.background_revision,
            runtime.motion.appearance.clone(),
            width,
            height,
            surface.clone(),
        ));
        Some(surface)
    }

    fn paint(
        &self,
        cr: &Context,
        state: &Arc<Mutex<EditorState>>,
        pose: StaticImageTransform,
        w: f64,
        h: f64,
        gallery: bool,
    ) -> Option<ScreenRect> {
        let runtime = self.runtime.borrow();
        if self.card.borrow().is_none() {
            *self.card.borrow_mut() = self.load_card(state, &runtime);
        }
        let cached = self.card.borrow();
        let card = cached.as_ref()?;
        let motion = &runtime.motion;
        let (sw, sh) = motion_render::motion_source_size(&card.surface, card.scale);
        let composition = motion_render::motion_canvas(sw, sh, &motion.appearance, &motion.frame);
        let aspect = composition.canvas_width / composition.canvas_height.max(1.0);
        let (fw, fh) = motion_render::fit_stage_aspect(w, h, (!gallery).then_some(aspect));
        let width = (fw.round() as i32).max(1);
        let height = (fh.round() as i32).max(1);
        let _ = cr.save();
        // Layout buttons clip their entire child to the same CSS curve as the border.
        if !gallery {
            crate::capture::editor::render::rounded_rect_path(cr, 0.0, 0.0, w, h, 12.0);
            cr.clip();
        }
        let (left, top) = ((w - fw) * 0.5, (h - fh) * 0.5);
        cr.translate(left, top);
        cr.rectangle(0.0, 0.0, fw, fh);
        cr.clip();
        if let Some(background) = self.background(&runtime, width, height) {
            let _ = cr.set_source_surface(&background, 0.0, 0.0);
            let _ = cr.paint();
        }
        let stage = motion_render::MotionStage::output(fw, fh);
        let mut transform = pose.motion_transform();
        if gallery {
            // Give the tilted corners breathing room even on a zero-padding canvas.
            // Keep the actual pose and the full-bleed backdrop unchanged.
            let mut base = transform;
            base.scale = 1.0;
            let layout = motion_render::CardLayout::new(composition, stage, base, (0.5, 0.5));
            let (_, _, card_w, card_h) = layout.view_bounds();
            transform.scale *= (fw * 0.84 / card_w.max(1.0))
                .min(fh * 0.84 / card_h.max(1.0))
                .min(1.0);
        }
        if self.motion {
            motion_render::paint_motion_foreground(
                cr,
                width,
                height,
                stage,
                &card.surface,
                motion,
                runtime.watermark_surface.as_ref(),
                preview_time(&runtime),
                false,
                true,
                card.scale,
                Some(transform),
                1.0,
                None,
            );
        } else {
            let composition = if !gallery {
                let reach = motion_render::static_card_reach(
                    &composition,
                    &motion.appearance,
                    card.surface.width() as u32,
                );
                motion_render::fit_tilted_static_layout(composition, transform, reach)
            } else {
                composition
            };
            motion_render::draw_frozen_card(
                cr,
                &card.surface,
                composition,
                stage,
                transform,
                &motion.appearance,
            );
            motion_render::paint_canvas_watermark(
                cr,
                stage,
                &motion.watermark,
                runtime.watermark_surface.as_ref(),
            );
        }
        let _ = cr.restore();
        Some(ScreenRect {
            x: left,
            y: top,
            width: fw,
            height: fh,
        })
    }
}

/// The raised well the card sits in, shared with the other Motion fields.
fn paint_well(cr: &Context, w: f64, h: f64, radius: f64, light: bool) {
    crate::capture::editor::render::rounded_rect_path(cr, 0.0, 0.0, w, h, radius);
    if light {
        cr.set_source_rgba(0.067, 0.094, 0.16, 0.10);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.07);
    }
    cr.fill_preserve().ok();
    if light {
        cr.set_source_rgba(0.067, 0.094, 0.16, 0.16);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    }
    cr.fill().ok();
}

fn widget_is_light(widget: &impl gtk4::glib::object::IsA<gtk4::Widget>) -> bool {
    let mut current = Some(widget.clone().upcast::<gtk4::Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

const KNOB: f64 = 12.0;

pub(in crate::capture::editor) fn paint_controller(
    cr: &Context,
    pose: StaticImageTransform,
    mode: TransformMode,
    w: f64,
    h: f64,
) {
    let (x, y) = match mode {
        TransformMode::Tilt => (
            pose.yaw / StaticImageTransform::MAX_TILT,
            pose.pitch / StaticImageTransform::MAX_TILT,
        ),
        TransformMode::Zoom => (pose.pos_x, pose.pos_y),
    };
    let cx = w * 0.5 + x * (w * 0.5 - KNOB - 2.0).max(0.0);
    let cy = h * 0.5 + y * (h * 0.5 - KNOB - 2.0).max(0.0);
    let _ = cr.save();
    if mode == TransformMode::Zoom {
        crate::capture::editor::render::rounded_rect_path(cr, 0.0, 0.0, w, h, 12.0);
        cr.clip();
        let vw = w / pose.zoom;
        let vh = h / pose.zoom;
        cr.rectangle(0.0, 0.0, w, h);
        crate::capture::editor::render::rounded_rect_path(
            cr,
            cx - vw / 2.0,
            cy - vh / 2.0,
            vw,
            vh,
            8.0,
        );
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.51);
        let _ = cr.fill();
    }
    // Paths are not part of the Cairo clip/gstate. Start the knob cleanly
    // so a watermark or well outline cannot leave a stray diagonal line.
    cr.new_path();
    cr.arc(cx, cy, KNOB, 0.0, TAU);
    cr.set_source_rgba(0.85, 0.85, 0.85, 0.86);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 0.404, 0.051, 0.95);
    cr.set_line_width(ui_px_f(1.4));
    let _ = cr.stroke();
    let _ = cr.restore();
}

/// The Transform page's preview card: the image at the live pose, on the same
/// raised well as the other fields. Dragging moves it in Zoom mode and
/// tilts it in Tilt mode.
#[derive(Clone)]
pub(super) struct TransformPreview {
    area: DrawingArea,
    pose: Rc<Cell<StaticImageTransform>>,
    scene: Rc<Cell<Option<ScreenRect>>>,

    mode: Rc<Cell<TransformMode>>,
    listeners: Rc<RefCell<Vec<Rc<dyn Fn(StaticImageTransform)>>>>,
    interaction_started: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
    interaction_ended: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
}

impl TransformPreview {
    pub(super) fn new(state: &Arc<Mutex<EditorState>>, texture: CardTexture) -> Self {
        let area = DrawingArea::new();
        area.set_content_height(ui_px(96.0));
        area.set_hexpand(true);
        area.add_css_class("editor-transform-preview");
        area.set_can_target(true);

        let preview = Self {
            area: area.clone(),
            pose: texture.pose.clone(),
            scene: Default::default(),

            mode: Rc::new(Cell::new(TransformMode::Zoom)),
            listeners: Rc::new(RefCell::new(Vec::new())),
            interaction_started: Rc::new(RefCell::new(Vec::new())),
            interaction_ended: Rc::new(RefCell::new(Vec::new())),
        };
        preview.set_mode(TransformMode::Zoom);

        texture.watch(&area, state);
        area.set_draw_func({
            let preview = preview.clone();
            let state = state.clone();
            move |widget, cr, width, height| {
                let w = f64::from(width.max(1));
                let h = f64::from(height.max(1));
                paint_well(cr, w, h, 12.0, widget_is_light(widget));
                let pose = preview.pose.get();
                let overview = StaticImageTransform {
                    zoom: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    ..pose
                };
                let scene = texture.paint(cr, &state, overview, w, h, false);
                preview.scene.set(scene);
                if let Some(scene) = scene {
                    cr.save().ok();
                    cr.translate(scene.x, scene.y);
                    paint_controller(cr, pose, preview.mode.get(), scene.width, scene.height);
                    cr.restore().ok();
                }
            }
        });

        let drag = GestureDrag::new();
        drag.set_button(1);
        drag.connect_drag_begin({
            let preview = preview.clone();
            move |_, x, y| {
                for listener in preview.interaction_started.borrow().iter() {
                    listener();
                }
                preview.move_knob(x, y);
            }
        });
        drag.connect_drag_update({
            let preview = preview.clone();
            move |drag, dx, dy| {
                if let Some((x, y)) = drag.start_point() {
                    preview.move_knob(x + dx, y + dy);
                }
            }
        });
        drag.connect_drag_end({
            let preview = preview.clone();
            move |_, _, _| {
                for listener in preview.interaction_ended.borrow().iter().cloned() {
                    listener();
                }
            }
        });
        area.add_controller(drag);
        preview
    }

    fn move_knob(&self, x: f64, y: f64) {
        let Some(scene) = self.scene.get() else {
            return;
        };
        let axis = |point: f64, extent: f64| {
            let half = extent * 0.5;
            ((point - half) / (half - KNOB - 2.0).max(1.0)).clamp(-1.0, 1.0)
        };
        let x = axis(x - scene.x, scene.width);
        let y = axis(y - scene.y, scene.height);
        let mut pose = self.pose.get();
        match self.mode.get() {
            TransformMode::Tilt => pose.tilt_to(x, y),
            TransformMode::Zoom => {
                pose.pos_x = x;
                pose.pos_y = y;
            }
        }
        self.emit(pose);
    }

    pub(super) fn widget(&self) -> DrawingArea {
        self.area.clone()
    }

    pub(super) fn set_mode(&self, mode: TransformMode) {
        self.mode.set(mode);
        self.area.queue_draw();
        let cursor = match mode {
            TransformMode::Zoom => "move",
            TransformMode::Tilt => "grab",
        };
        self.area
            .set_cursor(gtk4::gdk::Cursor::from_name(cursor, None).as_ref());
        self.area.set_tooltip_text(Some(&match mode {
            TransformMode::Zoom => t("Drag to move the zoom viewport"),
            TransformMode::Tilt => t("Drag the knob or click anywhere to tilt"),
        }));
    }

    /// Seats the card on a pose without notifying listeners, so sliders, undo
    /// and layout picks can drive it without feeding back.
    pub(super) fn set_transform(&self, pose: StaticImageTransform) {
        if self.pose.replace(pose) != pose {
            self.area.queue_draw();
        }
    }

    pub(super) fn connect_changed(&self, listener: impl Fn(StaticImageTransform) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(listener));
    }

    pub(super) fn connect_interaction(
        &self,
        started: impl Fn() + 'static,
        ended: impl Fn() + 'static,
    ) {
        self.interaction_started.borrow_mut().push(Rc::new(started));
        self.interaction_ended.borrow_mut().push(Rc::new(ended));
    }

    pub(super) fn pose(&self) -> StaticImageTransform {
        self.pose.get()
    }

    pub(super) fn emit(&self, pose: StaticImageTransform) {
        self.set_transform(pose);
        for listener in self.listeners.borrow().iter().cloned() {
            listener(pose);
        }
    }
}

/// Full-width previews share the active scene. The first restores the last
/// manually adjusted pose after sampling one or more presets.
pub(super) fn transform_layouts_section(
    state: &Arc<Mutex<EditorState>>,
    texture: &CardTexture,
    on_pick: Rc<dyn Fn(StaticImageTransform)>,
) -> gtk4::Box {
    let section = motion_settings_section("Layouts");
    section.set_spacing(ui_px(9.0));
    section.set_margin_top(ui_px(6.0));
    section.set_hexpand(true);
    for layout in std::iter::once(None).chain(TRANSFORM_LAYOUTS.iter().map(Some)) {
        let preset = layout.map(TransformLayout::pose);
        let name = t(layout.map_or("Custom Layout", |layout| layout.label));
        let button = Button::new();
        button.set_has_frame(false);
        button.add_css_class("editor-transform-layout");
        button.set_overflow(gtk4::Overflow::Hidden);
        button.update_property(&[gtk4::accessible::Property::Label(&name)]);
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_can_target(false);
        texture.tiles.borrow_mut().push(LayoutTile {
            area: area.downgrade(),
            button: button.downgrade(),
            preset,
        });
        area.set_draw_func({
            let state = state.clone();
            let texture = texture.clone();
            move |_, cr, width, height| {
                let pose = preset.unwrap_or_else(|| texture.custom_pose.get());
                let (w, h) = (f64::from(width), f64::from(height));
                let _ = texture.paint(cr, &state, pose, w, h, true);
            }
        });
        if preset.is_none() {
            let overlay = gtk4::Overlay::new();
            overlay.set_child(Some(&area));
            let badge = gtk4::Label::new(Some(&name));
            badge.add_css_class("editor-custom-layout-label");
            badge.set_halign(gtk4::Align::Center);
            badge.set_valign(gtk4::Align::End);
            badge.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            badge.set_can_target(false);
            overlay.add_overlay(&badge);
            overlay.set_clip_overlay(&badge, true);
            button.set_child(Some(&overlay));
        } else {
            button.set_tooltip_text(Some(&name));
            button.set_child(Some(&area));
        }
        button.connect_clicked({
            let on_pick = on_pick.clone();
            let custom_pose = texture.custom_pose.clone();
            move |_| on_pick(preset.unwrap_or_else(|| custom_pose.get()))
        });
        section.append(&button);
    }
    section
}

pub(super) fn transform_reset_icon() -> DrawingArea {
    super::motion_mode::appearance_tabs::panel_line_icon(|cr| {
        cr.move_to(2.5, 7.5);
        cr.arc(
            9.5,
            9.0,
            6.0,
            -135.0_f64.to_radians(),
            160.0_f64.to_radians(),
        );
        cr.move_to(2.5, 3.0);
        cr.line_to(2.5, 7.5);
        cr.line_to(7.0, 7.5);
    })
}
