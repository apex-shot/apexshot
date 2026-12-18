//! The still image editor's Transform page.
//!
//! The card preview drives the frozen camera pose the way the Linux editor's
//! right sidebar does: Zoom moves the viewport and tilts the card in Tilt mode.
//! Layout tiles seat the documented poses, the sliders fine-tune them, and the
//! reset clears the whole pose in one undo step.

use gtk4::cairo::{Context, ImageSurface};
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DrawingArea, GestureDrag, Grid, Label, Orientation, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;

use super::annotate::EditorHost;
use super::ui_support::px;
use crate::capture::editor::render::rounded_rect_path;
use crate::capture::editor::state::background::Layout;
use crate::capture::editor::types::{AnnotationAction, Tool};
use crate::i18n::t;
use crate::recording::editor::model::{MAX_MOTION_ZOOM, MIN_MOTION_ZOOM};
use crate::video_editor::side_panel::FilledSlider;

/// Which control the preview card drives: dragging moves the zoom viewport
/// in Zoom mode and tilts the card in Tilt mode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TransformMode {
    Zoom,
    Tilt,
}

impl TransformMode {
    fn label(self) -> &'static str {
        match self {
            Self::Zoom => "Zoom",
            Self::Tilt => "Tilt",
        }
    }
}

/// A named camera pose a layout tile applies.
struct TransformLayout {
    label: &'static str,
    yaw: f64,
    pitch: f64,
    roll: f64,
}

impl TransformLayout {
    fn pose(&self) -> crate::capture::editor::image_transform::StaticImageTransform {
        use crate::capture::editor::image_transform::StaticImageTransform;
        StaticImageTransform {
            yaw: self.yaw,
            pitch: self.pitch,
            roll: self.roll,
            ..StaticImageTransform::default()
        }
    }
}

const TRANSFORM_LAYOUTS: [TransformLayout; 8] = [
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

/// The preview and layout tiles share one cached card surface and fill
/// surface, keyed so undo, redo and effects rebuilds repaint from fresh pixels.
#[derive(Clone)]
struct Texture {
    host: Option<Rc<EditorHost>>,
    background: Rc<RefCell<Option<(u64, i32, i32, ImageSurface)>>>,
    card: Rc<RefCell<Option<CachedCard>>>,
}

struct CachedCard {
    revision: u64,
    actions: Vec<AnnotationAction>,
    radius_bits: u64,
    width: u32,
    height: u32,
    surface: ImageSurface,
}

impl Texture {
    fn new(host: Option<Rc<EditorHost>>) -> Self {
        Self {
            host,
            background: Rc::new(RefCell::new(None)),
            card: Rc::new(RefCell::new(None)),
        }
    }

    fn background_surface(&self, state: &EditorState, layout: Layout) -> Option<ImageSurface> {
        if !state.background.has_fill() {
            return None;
        }
        let width = layout.width.round() as i32;
        let height = layout.height.round() as i32;
        let key = (state.background.revision, width, height);
        if let Some((revision, w, h, surface)) = self.background.borrow().as_ref() {
            if (*revision, *w, *h) == key {
                return Some(surface.clone());
            }
        }
        let max_edge = layout.width.max(layout.height).max(1.0);
        let surface = state.background.surface(layout, max_edge)?;
        *self.background.borrow_mut() = Some((key.0, key.1, key.2, surface.clone()));
        Some(surface)
    }

    fn card_surface(
        &self,
        state: &EditorState,
        layout: Layout,
        image_width: u32,
        image_height: u32,
    ) -> Option<ImageSurface> {
        let revision = state.working_image_revision;
        let radius_bits = layout.radius.to_bits();
        if let Some(cached) = self.card.borrow().as_ref() {
            if cached.revision == revision
                && cached.actions == state.actions
                && cached.radius_bits == radius_bits
                && cached.width == image_width
                && cached.height == image_height
            {
                return Some(cached.surface.clone());
            }
        }
        let source = crate::capture::editor::render::rgba_image_to_surface(&state.working_image)?;
        let surface = state
            .card_surface_from_source(&source, layout.radius, image_width, image_height)
            .ok()?;
        *self.card.borrow_mut() = Some(CachedCard {
            revision,
            actions: state.actions.clone(),
            radius_bits,
            width: image_width,
            height: image_height,
            surface: surface.clone(),
        });
        Some(surface)
    }

    fn paint(
        &self,
        cr: &Context,
        pose: crate::capture::editor::image_transform::StaticImageTransform,
        w: f64,
        h: f64,
    ) {
        let Some(host) = &self.host else {
            return;
        };
        let _ = host.read(|state| {
            let (image_width, image_height) = state.working_image.dimensions();
            if image_width == 0 || image_height == 0 {
                return;
            }
            let layout = state.background.layout(image_width, image_height);
            let aspect = Some(layout.width / layout.height.max(1.0));
            let (fit_w, fit_h) = fit_stage_aspect(w, h, aspect);
            let scale = (fit_w / layout.width.max(1.0)).max(0.0001);
            let ox = (w - fit_w) * 0.5;
            let oy = (h - fit_h) * 0.5;
            let pose = pose.sanitized();
            let over_fill = state.background.has_fill();

            let _ = cr.save();
            rounded_rect_path(cr, 0.0, 0.0, w, h, 12.0);
            cr.clip();
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            cr.rectangle(0.0, 0.0, layout.width, layout.height);
            cr.clip();

            if let Some(background) = self.background_surface(state, layout) {
                let _ = cr.save();
                let background_width = f64::from(background.width().max(1));
                let background_height = f64::from(background.height().max(1));
                cr.scale(
                    layout.width / background_width,
                    layout.height / background_height,
                );
                let _ = cr.set_source_surface(&background, 0.0, 0.0);
                cr.source().set_extend(gtk4::cairo::Extend::Pad);
                let _ = cr.paint();
                let _ = cr.restore();
            }
            if let Some(shadow) = crate::capture::editor::shadow_render::geometry(
                layout,
                f64::from(image_width),
                f64::from(image_height),
                pose,
                &state.scene_shadow,
            ) {
                crate::capture::editor::render::scene_shadow::paint_shadow(cr, shadow, false);
            }
            let mut style = crate::capture::editor::style_render::StyleGeometry::new(
                layout,
                f64::from(image_width),
                f64::from(image_height),
                pose,
                state.background.frame_style,
            );
            style.over_fill = over_fill;
            style.paint_backings(cr);
            style.paint_underlay(cr);
            if let Some(card) = self.card_surface(state, layout, image_width, image_height) {
                crate::capture::editor::transform_render::paint_card(
                    cr,
                    &card,
                    layout,
                    f64::from(image_width),
                    f64::from(image_height),
                    pose,
                    crate::capture::editor::transform_render::Quality::Preview,
                );
                style.paint_frame(cr);
            }
            let _ = cr.restore();
        });
    }
}

fn fit_stage_aspect(width: f64, height: f64, aspect: Option<f64>) -> (f64, f64) {
    let Some(aspect) = aspect else {
        return (width, height);
    };
    let aspect = aspect.max(0.0001);
    let fitted_width = width.min(height * aspect);
    (fitted_width, fitted_width / aspect)
}

fn widget_is_light(widget: &(impl gtk4::glib::object::IsA<gtk4::Widget> + Clone)) -> bool {
    let mut current = Some(widget.clone().upcast::<gtk4::Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

fn paint_well(cr: &Context, w: f64, h: f64, radius: f64, light: bool) {
    rounded_rect_path(cr, 0.0, 0.0, w, h, radius);
    if light {
        cr.set_source_rgba(0.067, 0.094, 0.16, 0.10);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.07);
    }
    let _ = cr.fill_preserve();
    if light {
        cr.set_source_rgba(0.067, 0.094, 0.16, 0.16);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    }
    let _ = cr.fill();
}

const KNOB: f64 = 12.0;

fn paint_controller(
    cr: &Context,
    pose: crate::capture::editor::image_transform::StaticImageTransform,
    mode: TransformMode,
    w: f64,
    h: f64,
) {
    use crate::capture::editor::image_transform::StaticImageTransform;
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
        rounded_rect_path(cr, 0.0, 0.0, w, h, 12.0);
        cr.clip();
        let zoom = pose.zoom.max(0.01);
        let vw = w / zoom;
        let vh = h / zoom;
        cr.rectangle(0.0, 0.0, w, h);
        rounded_rect_path(cr, cx - vw / 2.0, cy - vh / 2.0, vw, vh, 8.0);
        cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.51);
        let _ = cr.fill();
    }
    cr.new_path();
    cr.arc(cx, cy, KNOB, 0.0, TAU);
    cr.set_source_rgba(0.85, 0.85, 0.85, 0.86);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 0.404, 0.051, 0.95);
    cr.set_line_width(1.4);
    let _ = cr.stroke();
    let _ = cr.restore();
}

/// The Transform page's preview card: the image at the live pose, on the
/// raised well the other fields use. Dragging moves it in Zoom mode and
/// tilts it in Tilt mode.
#[derive(Clone)]
struct TransformPreview {
    area: DrawingArea,
    pose: Rc<Cell<crate::capture::editor::image_transform::StaticImageTransform>>,
    mode: Rc<Cell<TransformMode>>,
    listeners:
        Rc<RefCell<Vec<Rc<dyn Fn(crate::capture::editor::image_transform::StaticImageTransform)>>>>,
    interaction_started: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
    interaction_ended: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
}

impl TransformPreview {
    fn new(texture: Texture, scale: f64) -> Self {
        let area = DrawingArea::new();
        area.set_content_height(px(96.0, scale));
        area.set_hexpand(true);
        area.add_css_class("image-editor-transform-preview");
        area.set_can_target(true);

        let preview = Self {
            area: area.clone(),
            pose: Rc::new(Cell::new(
                crate::capture::editor::image_transform::StaticImageTransform::default(),
            )),
            mode: Rc::new(Cell::new(TransformMode::Zoom)),
            listeners: Rc::new(RefCell::new(Vec::new())),
            interaction_started: Rc::new(RefCell::new(Vec::new())),
            interaction_ended: Rc::new(RefCell::new(Vec::new())),
        };
        preview.set_mode(TransformMode::Zoom);

        area.set_draw_func({
            let preview = preview.clone();
            move |widget, cr, width, height| {
                let w = f64::from(width.max(1));
                let h = f64::from(height.max(1));
                paint_well(cr, w, h, 12.0, widget_is_light(widget));
                let pose = preview.pose.get();
                let overview = crate::capture::editor::image_transform::StaticImageTransform {
                    zoom: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    ..pose
                };
                texture.paint(cr, overview, w, h);
                paint_controller(cr, pose, preview.mode.get(), w, h);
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
        let axis = |point: f64, extent: i32| {
            let half = f64::from(extent) * 0.5;
            ((point - half) / (half - KNOB - 2.0).max(1.0)).clamp(-1.0, 1.0)
        };
        let x = axis(x, self.area.width());
        let y = axis(y, self.area.height());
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

    fn set_mode(&self, mode: TransformMode) {
        self.mode.set(mode);
        self.area.queue_draw();
        let cursor = match mode {
            TransformMode::Zoom => "move",
            TransformMode::Tilt => "grab",
        };
        self.area
            .set_cursor(gtk4::gdk::Cursor::from_name(cursor, None).as_ref());
        self.area.set_tooltip_text(Some(&t(match mode {
            TransformMode::Zoom => "Drag to move the zoom viewport",
            TransformMode::Tilt => "Drag the knob or click anywhere to tilt",
        })));
    }

    /// Seats the card on a pose without notifying listeners.
    fn set_transform(&self, pose: crate::capture::editor::image_transform::StaticImageTransform) {
        if self.pose.replace(pose) != pose {
            self.area.queue_draw();
        }
    }

    fn connect_changed(
        &self,
        listener: impl Fn(crate::capture::editor::image_transform::StaticImageTransform) + 'static,
    ) {
        self.listeners.borrow_mut().push(Rc::new(listener));
    }

    fn connect_interaction(&self, started: impl Fn() + 'static, ended: impl Fn() + 'static) {
        self.interaction_started.borrow_mut().push(Rc::new(started));
        self.interaction_ended.borrow_mut().push(Rc::new(ended));
    }

    fn emit(&self, pose: crate::capture::editor::image_transform::StaticImageTransform) {
        self.set_transform(pose);
        for listener in self.listeners.borrow().iter().cloned() {
            listener(pose);
        }
    }
}

#[derive(Clone)]
pub(super) struct TransformPanel {
    pub(super) root: GtkBox,
    sync: Rc<dyn Fn()>,
}

impl TransformPanel {
    pub(super) fn sync(&self) {
        (self.sync)();
    }
}

pub(super) fn build_transform_panel(scale: f64, host: Option<&Rc<EditorHost>>) -> TransformPanel {
    use crate::capture::editor::image_transform::StaticImageTransform;

    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    body.add_css_class("image-editor-inspector-body");
    body.add_css_class("image-editor-transform-panel-shell");
    body.add_css_class("image-editor-appearance-pages");
    body.set_hexpand(false);
    body.set_sensitive(host.is_some());

    let texture = Texture::new(host.cloned());
    let preview = TransformPreview::new(texture.clone(), scale);

    let initial = host
        .and_then(|host| host.read(|st| st.static_image_transform))
        .unwrap_or_default()
        .sanitized();

    let zoom_tab = transform_mode_tab(TransformMode::Zoom, scale);
    let tilt_tab = transform_mode_tab(TransformMode::Tilt, scale);
    tilt_tab.set_group(Some(&zoom_tab));
    let mode_row = GtkBox::new(Orientation::Horizontal, 0);
    mode_row.add_css_class("image-editor-transform-tabs");
    mode_row.set_homogeneous(true);
    mode_row.set_hexpand(true);
    mode_row.append(&zoom_tab);
    mode_row.append(&tilt_tab);
    zoom_tab.set_active(true);

    let reset = Button::new();
    reset.add_css_class("image-editor-transform-reset");
    reset.set_has_frame(false);
    reset.set_child(Some(&transform_reset_icon(scale)));
    reset.set_tooltip_text(Some(&t("Reset transforms")));
    reset.set_valign(Align::Center);
    reset.set_sensitive(!initial.is_identity());

    let controls_row = GtkBox::new(Orientation::Horizontal, px(8.0, scale));
    controls_row.append(&mode_row);
    controls_row.append(&reset);
    body.append(&controls_row);

    let zoom = FilledSlider::new(
        &t("Zoom"),
        MIN_MOTION_ZOOM * 100.0,
        MAX_MOTION_ZOOM * 100.0,
        initial.zoom * 100.0,
        1.0,
        0,
        scale,
    )
    .with_suffix("%");
    let zoom_row = zoom.widget();
    zoom_row.set_tooltip_text(Some(&t("Zoom the image inside the composition")));

    let roll = FilledSlider::new(&t("Rotation"), -180.0, 180.0, initial.roll, 1.0, 0, scale)
        .with_suffix("\u{00b0}");
    let rotation_row = roll.widget();
    rotation_row.set_visible(false);
    rotation_row.set_tooltip_text(Some(&t("In-plane rotation of the image card")));

    let perspective = FilledSlider::new(
        &t("Perspective"),
        0.0,
        100.0,
        initial.perspective * 100.0,
        1.0,
        0,
        scale,
    )
    .with_suffix("%");
    perspective.widget().set_sensitive(false);
    perspective
        .widget()
        .set_tooltip_text(Some(&t("Tilt the image with Zoom or Rotation first")));

    body.append(&preview.area);
    body.append(&zoom_row);
    body.append(&rotation_row);
    body.append(&perspective.widget());

    let syncing = Rc::new(Cell::new(false));
    let apply_pose: Rc<dyn Fn(StaticImageTransform)> = {
        let preview = preview.clone();
        let zoom = zoom.clone();
        let roll = roll.clone();
        let perspective = perspective.clone();
        let reset = reset.clone();
        let syncing = syncing.clone();
        Rc::new(move |pose: StaticImageTransform| {
            let pose = pose.sanitized();
            syncing.set(true);
            zoom.set_value(pose.zoom * 100.0);
            roll.set_value(pose.roll);
            perspective.set_value(pose.perspective * 100.0);
            reset.set_sensitive(!pose.is_identity());
            preview.set_transform(pose);
            syncing.set(false);
        })
    };

    let begin: Rc<dyn Fn()> = {
        let host = host.cloned();
        Rc::new(move || {
            if let Some(host) = &host {
                if host.read(|st| st.selected_tool) != Some(Tool::Background) {
                    host.set_tool(Tool::Background);
                }
                host.mutate(|st| {
                    st.begin_history_interaction();
                });
            }
        })
    };
    let end: Rc<dyn Fn()> = {
        let host = host.cloned();
        Rc::new(move || {
            if let Some(host) = &host {
                host.mutate(|st| {
                    st.finish_history_interaction();
                });
            }
        })
    };

    let write_pose: Rc<dyn Fn(StaticImageTransform)> = {
        let host = host.cloned();
        let apply_pose = apply_pose.clone();
        Rc::new(move |pose: StaticImageTransform| {
            let pose = pose.sanitized();
            if let Some(host) = &host {
                host.mutate(|st| {
                    st.set_static_image_transform(pose);
                });
            }
            apply_pose(pose);
        })
    };

    tilt_tab.connect_toggled({
        let zoom_row = zoom_row.clone();
        let rotation_row = rotation_row.clone();
        let perspective = perspective.clone();
        let preview = preview.clone();
        move |tab| {
            let tilt = tab.is_active();
            zoom_row.set_visible(!tilt);
            rotation_row.set_visible(tilt);
            perspective.widget().set_sensitive(tilt);
            preview.set_mode(if tilt {
                TransformMode::Tilt
            } else {
                TransformMode::Zoom
            });
        }
    });

    reset.connect_clicked({
        let begin = begin.clone();
        let end = end.clone();
        let write_pose = write_pose.clone();
        move |_| {
            begin();
            write_pose(StaticImageTransform::default());
            end();
        }
    });

    for (slider, keyboard_step, update) in [
        (zoom.clone(), 1.0_f64, {
            let write_pose = write_pose.clone();
            let host = host.cloned();
            Rc::new(move |value: f64| {
                let mut pose = host
                    .as_ref()
                    .and_then(|host| host.read(|st| st.static_image_transform))
                    .unwrap_or_default();
                pose.zoom = value / 100.0;
                write_pose(pose);
            }) as Rc<dyn Fn(f64)>
        }),
        (roll.clone(), 1.0, {
            let write_pose = write_pose.clone();
            let host = host.cloned();
            Rc::new(move |value: f64| {
                let mut pose = host
                    .as_ref()
                    .and_then(|host| host.read(|st| st.static_image_transform))
                    .unwrap_or_default();
                pose.roll = value;
                write_pose(pose);
            }) as Rc<dyn Fn(f64)>
        }),
        (perspective.clone(), 1.0, {
            let write_pose = write_pose.clone();
            let host = host.cloned();
            Rc::new(move |value: f64| {
                let mut pose = host
                    .as_ref()
                    .and_then(|host| host.read(|st| st.static_image_transform))
                    .unwrap_or_default();
                pose.perspective = value / 100.0;
                write_pose(pose);
            }) as Rc<dyn Fn(f64)>
        }),
    ] {
        slider.on_interaction(begin.clone(), end.clone());
        slider.enable_keyboard(keyboard_step);
        slider.on_change({
            let syncing = syncing.clone();
            let update = update.clone();
            Rc::new(move |value| {
                if syncing.get() {
                    return;
                }
                update(value);
            })
        });
    }

    preview.connect_interaction(
        {
            let begin = begin.clone();
            move || begin()
        },
        {
            let end = end.clone();
            move || end()
        },
    );
    preview.connect_changed({
        let write_pose = write_pose.clone();
        move |pose| write_pose(pose)
    });

    let layouts = transform_layouts_section(&texture, scale, {
        let begin = begin.clone();
        let end = end.clone();
        let write_pose = write_pose.clone();
        Rc::new(move |pose: StaticImageTransform| {
            begin();
            write_pose(pose);
            end();
        })
    });
    body.append(&layouts);

    let sync: Rc<dyn Fn()> = {
        let host = host.cloned();
        let apply_pose = apply_pose.clone();
        Rc::new(move || {
            let pose = host
                .as_ref()
                .and_then(|host| host.read(|st| st.static_image_transform))
                .unwrap_or_default();
            apply_pose(pose);
        })
    };
    sync();

    TransformPanel { root: body, sync }
}

fn transform_mode_tab(mode: TransformMode, scale: f64) -> ToggleButton {
    let name = t(mode.label());
    let icon = panel_line_icon(scale, move |cr| match mode {
        TransformMode::Zoom => {
            cr.arc(7.5, 7.5, 6.0, 0.0, TAU);
            cr.move_to(12.0, 12.0);
            cr.line_to(16.5, 16.5);
            cr.move_to(5.2, 7.5);
            cr.line_to(9.8, 7.5);
            cr.move_to(7.5, 5.2);
            cr.line_to(7.5, 9.8);
        }
        TransformMode::Tilt => {
            cr.arc(9.0, 9.0, 7.5, 0.0, TAU);
            cr.move_to(9.0, 1.5);
            cr.curve_to(5.5, 4.5, 5.5, 13.5, 9.0, 16.5);
            cr.move_to(1.5, 9.0);
            cr.curve_to(5.0, 11.5, 13.0, 11.5, 16.5, 9.0);
        }
    });
    let content = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    content.set_halign(Align::Center);
    content.append(&icon);
    let label = Label::new(Some(&name));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    content.append(&label);

    let tab = ToggleButton::new();
    tab.set_has_frame(false);
    tab.set_hexpand(true);
    tab.set_child(Some(&content));
    tab.set_tooltip_text(Some(&name));
    tab.update_property(&[gtk4::accessible::Property::Label(&name)]);
    tab.add_css_class("image-editor-transform-mode");
    tab
}

fn panel_line_icon(draw: impl Fn(&Context) + 'static, scale: f64) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(px(18.0, scale));
    area.set_content_height(px(18.0, scale));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, context, width, height| {
        let color = widget.color();
        context.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        context.set_line_cap(gtk4::cairo::LineCap::Round);
        context.set_line_join(gtk4::cairo::LineJoin::Round);
        let scale = (f64::from(width.min(height)) / 18.0).max(0.1);
        let _ = context.save();
        context.scale(scale, scale);
        context.set_line_width(1.5);
        draw(context);
        let _ = context.stroke();
        let _ = context.restore();
    });
    area
}

fn transform_reset_icon(scale: f64) -> DrawingArea {
    panel_line_icon(
        |cr| {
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
        },
        scale,
    )
}

/// One layout tile: the image at the layout's pose with its name under it.
fn transform_layout_tile(
    texture: &Texture,
    layout: &'static TransformLayout,
    scale: f64,
    on_pick: Rc<dyn Fn(crate::capture::editor::image_transform::StaticImageTransform)>,
) -> GtkBox {
    let area = DrawingArea::new();
    area.set_content_height(px(68.0, scale));
    area.set_hexpand(true);
    area.set_can_target(false);
    let pose = layout.pose();
    let tile_texture = texture.clone();
    area.set_draw_func(move |widget, cr, width, height| {
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));
        paint_well(cr, w, h, 12.0, widget_is_light(widget));
        tile_texture.paint(cr, pose, w, h);
    });

    let name = t(layout.label);
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("image-editor-transform-layout");
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    button.set_child(Some(&area));
    button.connect_clicked(move |_| on_pick(layout.pose()));

    let caption = Label::new(Some(&name));
    caption.add_css_class("image-editor-frame-style-label");
    caption.set_halign(Align::Center);
    caption.set_xalign(0.5);
    caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let cell = GtkBox::new(Orientation::Vertical, px(4.0, scale));
    cell.set_hexpand(true);
    cell.set_halign(Align::Fill);
    cell.append(&button);
    cell.append(&caption);
    cell
}

/// The Layouts group: a heading over a grid of one tile per preset.
fn transform_layouts_section(
    texture: &Texture,
    scale: f64,
    on_pick: Rc<dyn Fn(crate::capture::editor::image_transform::StaticImageTransform)>,
) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    section.add_css_class("image-editor-motion-settings-section");
    section.add_css_class("image-editor-transform-layouts");
    section.set_margin_top(px(6.0, scale));
    let heading = Label::new(Some(&t("Layouts")));
    heading.add_css_class("image-editor-background-section-title");
    heading.set_xalign(0.0);
    section.append(&heading);
    let grid = Grid::new();
    grid.set_column_spacing(px(8.0, scale));
    grid.set_row_spacing(px(10.0, scale));
    grid.set_column_homogeneous(true);
    grid.set_row_homogeneous(false);
    grid.set_hexpand(true);
    grid.set_halign(Align::Fill);
    for (index, layout) in TRANSFORM_LAYOUTS.iter().enumerate() {
        let on_pick = on_pick.clone();
        let cell = transform_layout_tile(texture, layout, scale, on_pick);
        let column = i32::try_from(index % 2).unwrap_or(0);
        let row = i32::try_from(index / 2).unwrap_or(0);
        grid.attach(&cell, column, row, 1, 1);
    }
    section.append(&grid);
    section
}

#[cfg(test)]
mod tests {
    use super::{fit_stage_aspect, TRANSFORM_LAYOUTS};

    #[test]
    fn layout_presets_cover_the_eight_named_poses() {
        assert_eq!(TRANSFORM_LAYOUTS.len(), 8);
        assert_eq!(TRANSFORM_LAYOUTS[0].label, "Lean left");
        assert_eq!(TRANSFORM_LAYOUTS[7].label, "Diagonal");
        for layout in &TRANSFORM_LAYOUTS {
            assert!(!layout.label.trim().is_empty());
            assert!(!layout.pose().is_identity());
        }
    }

    #[test]
    fn stage_fit_keeps_the_composition_aspect() {
        let (w, h) = fit_stage_aspect(220.0, 96.0, Some(16.0 / 9.0));
        assert!((w / h - 16.0 / 9.0).abs() < 1e-6);
        assert!(w <= 220.0 && h <= 96.0);
    }
}
