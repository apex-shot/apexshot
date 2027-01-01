//! The layer drawn over the composed picture: annotations, the one being drawn,
//! selection chrome, the text box, crop and the transparent frame's edge. It
//! uses the GTK canvas's own drawing functions, so both editors look alike and
//! a gesture repaints only this layer.

use rune::Pixels;

use super::RuneImageEditorState;
use crate::capture::editor::color::selection_hit_padding_for_scale;
use crate::capture::editor::render::{
    arrow_handle_centres, clip_annotation_content_to_canvas, draw_annotation_action,
    draw_arrow_control_handles, draw_arrow_selection_outline, draw_crop_overlay, draw_draft_action,
    draw_pointer_handle, draw_preedit_underline, draw_selection_handles, draw_selection_outline,
    draw_text_caret, draw_text_chrome, rounded_rect_path, text_ink, TextBlock,
};
use crate::capture::editor::selection::{action_bounds_with_padding, action_resize_handles};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{
    AnnotationAction, BackgroundStyle, TextShapeKind, Tool, ViewTransform,
};

const CANVAS_RADIUS: f64 = 24.0;

impl RuneImageEditorState {
    /// The preview rounds a frame that has a fill, as the GTK canvas does. A
    /// bare screenshot keeps its own corners, and export is never affected.
    pub(super) fn frame_radius(&self) -> f32 {
        let filled = self.editor.as_ref().is_some_and(|editor| {
            editor.background_style != BackgroundStyle::None
                || !editor.static_image_transform.is_identity()
                || self.motion.active()
        });
        if filled {
            CANVAS_RADIUS as f32
        } else {
            0.0
        }
    }

    pub(super) fn transparent_frame(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.background_style == BackgroundStyle::None)
    }

    /// Whether the still is tilted or zoomed.
    #[cfg(test)]
    pub(super) fn pose_active(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| !editor.static_image_transform.is_identity())
    }

    /// The pose of the picture on screen. Motion's camera is not drawn over.
    fn seen_pose(&self) -> crate::capture::editor::image_transform::StaticImageTransform {
        if self.motion.active() {
            self.transform()
        } else {
            self.shown_pose
        }
    }

    /// Maps screenshot pixels to canvas points, as the GTK canvas does.
    pub(super) fn view_transform(&self) -> Option<ViewTransform> {
        let (x, y, width, _) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        let pose = self.seen_pose();
        // Motion's camera moves on its own; only a still's pose is drawn on.
        if !pose.is_identity() && self.motion.active() {
            return None;
        }
        let layout = if pose.is_identity() {
            editor.background_layout_for(&editor.working_image)
        } else {
            editor.posed_layout(&editor.working_image, pose.motion_transform())
        };
        let canvas_scale = f64::from(width) / layout.canvas_width.max(1.0);
        let mut t = ViewTransform::for_image(
            f64::from(editor.working_image.width()),
            f64::from(editor.working_image.height()),
        );
        t.offset_x = f64::from(x) + layout.image_rect.x * canvas_scale;
        t.offset_y = f64::from(y) + layout.image_rect.y * canvas_scale;
        t.scale = canvas_scale * layout.draw_scale;
        t.image_rect_x = layout.image_rect.x;
        t.image_rect_y = layout.image_rect.y;
        t.canvas_draw_scale = layout.draw_scale;
        t.canvas_offset_x = f64::from(x);
        t.canvas_offset_y = f64::from(y);
        t.canvas_scale = canvas_scale;
        t.canvas_width = layout.canvas_width;
        t.canvas_height = layout.canvas_height;
        t.has_background = true;
        if !pose.is_identity() {
            t.scale *= pose.zoom.max(0.01);
            t.static_preview = Some(crate::capture::editor::types::StaticPreviewView {
                transform: pose.motion_transform(),
                canvas_width: layout.canvas_width,
                canvas_height: layout.canvas_height,
                image_rect_x: layout.image_rect.x,
                image_rect_y: layout.image_rect.y,
                image_rect_width: layout.image_rect.width,
                image_rect_height: layout.image_rect.height,
                draw_scale: layout.draw_scale,
                canvas_offset_x: f64::from(x),
                canvas_offset_y: f64::from(y),
                canvas_scale,
            });
        }
        Some(t)
    }

    /// Redraws the layer into `self.overlay`, sized to the canvas.
    pub(super) fn paint_overlay(&self) -> Option<&Pixels> {
        let image = self.overlay_image()?;
        self.overlay
            .set(image.width(), image.height(), image.into_raw());
        Some(&self.overlay)
    }

    pub(super) fn overlay_image(&self) -> Option<image::RgbaImage> {
        let editor = self.editor.as_ref()?;
        // A played frame holds everything itself.
        if self.motion.live() {
            return None;
        }
        let titles = self.motion.titles();
        let posed = !self.seen_pose().is_identity();
        let filled = editor.background_style != BackgroundStyle::None;
        let width = self.canvas_size[0].round().max(1.0) as i32;
        let height = self.canvas_size[1].round().max(1.0) as i32;
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
        {
            let context = cairo::Context::new(&surface).ok()?;
            // Motion keeps the frame's outline while the card is posed.
            if !posed || self.motion.active() || !filled {
                self.draw_frame_edge(&context, editor);
            }
            if posed && !self.motion.active() {
                if let Some(t) = self.view_transform() {
                    self.draw_posed_document(&context, editor, t);
                }
            }
            if !posed {
                if let Some(mut t) = self.view_transform() {
                    if let Some(shift) = self.motion.card_shift(self.title_scene()) {
                        t.offset_x += shift.x;
                        t.offset_y += shift.y;
                    }
                    draw_document(&context, editor, t, self.motion.active());
                    if !self.motion.active() {
                        self.draw_new_text_drag(&context, editor, t, t);
                        self.draw_new_marker_drag(&context, editor, t, t);
                    }
                }
            }
            if let (Some(scene), Some((x, y, w, h))) = (self.title_scene(), self.image_rect()) {
                context.rectangle(x.into(), y.into(), w.into(), h.into());
                context.clip();
                self.motion.paint_titles(&context, scene);
            }
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().ok()?;
        Some(crate::capture::editor::render::cairo_argb_to_rgba_image(
            width as u32,
            height as u32,
            stride,
            data.as_ref(),
        ))
    }

    /// A posed still's annotations and chrome: drawn flat as on a level card,
    /// then carried through the card's own projection, so they show while they
    /// are made and sit where the export puts them.
    fn draw_posed_document(
        &self,
        context: &cairo::Context,
        editor: &EditorState,
        t: ViewTransform,
    ) {
        /// Room round the card for handles that hang over its edge.
        const PAD: f64 = 24.0;
        const MAX_EDGE: f64 = 4096.0;
        let Some((x, y, w, h)) = self.image_rect() else {
            return;
        };
        let idle = editor.actions.is_empty()
            && editor.draft_action().is_none()
            && editor.selected_tool != Tool::Crop
            && self.text_drag.is_none()
            && !matches!(self.gesture, super::interaction::Gesture::Number { .. });
        let Some(preview) = t.static_preview.filter(|_| !idle) else {
            return;
        };
        let half = (
            t.image_width * t.scale / 2.0,
            t.image_height * t.scale / 2.0,
        );
        let transform = preview.transform;
        let tilted = transform.rotation_x != 0.0
            || transform.rotation_y != 0.0
            || transform.rotation_z != 0.0;
        // Warping softens a layer drawn at one pixel per point.
        let sharpness: f64 = if tilted { 1.5 } else { 1.0 };
        let span = half.0.max(half.1) * 2.0 + PAD * 2.0;
        let sharpness = sharpness.min(MAX_EDGE / span.max(1.0));
        let width = ((half.0 + PAD) * 2.0 * sharpness).ceil().max(1.0);
        let height = ((half.1 + PAD) * 2.0 * sharpness).ceil().max(1.0);
        let Ok(layer) =
            cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
        else {
            return;
        };
        let pad = (
            width / sharpness / 2.0 - half.0,
            height / sharpness / 2.0 - half.1,
        );
        layer.set_device_scale(sharpness, sharpness);
        {
            let Ok(flat_context) = cairo::Context::new(&layer) else {
                return;
            };
            let mut flat = ViewTransform::for_image(t.image_width, t.image_height);
            flat.scale = t.scale;
            flat.offset_x = pad.0;
            flat.offset_y = pad.1;
            flat.canvas_scale = t.scale;
            flat.canvas_offset_x = pad.0;
            flat.canvas_offset_y = pad.1;
            draw_document(&flat_context, editor, flat, false);
            self.draw_new_text_drag(&flat_context, editor, t, flat);
            self.draw_new_marker_drag(&flat_context, editor, t, flat);
        }
        layer.flush();
        layer.set_device_scale(1.0, 1.0);
        let center = t.image_to_view(crate::capture::editor::types::Point {
            x: t.image_width / 2.0,
            y: t.image_height / 2.0,
        });
        let _ = context.save();
        context.rectangle(x.into(), y.into(), w.into(), h.into());
        context.clip();
        crate::capture::editor::window::motion_render::paint_posed_layer(
            context,
            &layer,
            half,
            pad,
            transform,
            (center.x, center.y),
        );
        let _ = context.restore();
    }

    /// The marker a press is about to place, with the pointer being pulled.
    /// `input` reads the pointer and `draw` places the marker.
    fn draw_new_marker_drag(
        &self,
        context: &cairo::Context,
        editor: &EditorState,
        input: ViewTransform,
        draw: ViewTransform,
    ) {
        let super::interaction::Gesture::Number { press, now } = self.gesture else {
            return;
        };
        let point = |at: (f64, f64)| {
            input.view_to_image_clamped(crate::capture::editor::types::Point { x: at.0, y: at.1 })
        };
        let marker = if super::interaction::dragged_pointer(press, now) {
            editor.number_marker(point(now), Some(point(press)))
        } else {
            editor.number_marker(point(press), None)
        };
        let _ = context.save();
        context.translate(draw.offset_x, draw.offset_y);
        context.scale(draw.scale, draw.scale);
        draw_annotation_action(context, &marker);
        let _ = context.restore();
    }

    /// The box, or a callout's pointer, being dragged out for a new block.
    fn draw_new_text_drag(
        &self,
        context: &cairo::Context,
        editor: &EditorState,
        input: ViewTransform,
        draw: ViewTransform,
    ) {
        let Some(super::interaction::TextDrag::Create { press, now }) = &self.text_drag else {
            return;
        };
        let place = |at| draw.image_to_view(input.view_to_image(at));
        let (press, now) = (place(*press), place(*now));
        let _ = context.save();
        context.new_path();
        if editor.text_shape == TextShapeKind::Callout {
            context.move_to(press.x, press.y);
            context.line_to(now.x, now.y);
        } else {
            let height = editor.text_pixel_size() * 1.5 * draw.scale;
            context.rectangle(
                press.x.min(now.x),
                press.y - height / 2.0,
                (now.x - press.x).abs(),
                height,
            );
        }
        context.set_dash(&[5.0, 4.0], 0.0);
        context.set_line_width(1.5);
        context.set_source_rgba(1.0, 1.0, 1.0, 0.9);
        let _ = context.stroke_preserve();
        context.set_dash(&[5.0, 4.0], 4.5);
        context.set_source_rgba(0.0, 0.0, 0.0, 0.6);
        let _ = context.stroke();
        let _ = context.restore();
    }

    /// With no background the frame is transparent, so a faint lift and a
    /// hairline show where it ends.
    fn draw_frame_edge(&self, context: &cairo::Context, editor: &EditorState) {
        if editor.background_style != BackgroundStyle::None {
            return;
        }
        let Some((x, y, w, h)) = self.image_rect() else {
            return;
        };
        let (x, y, w, h) = (f64::from(x), f64::from(y), f64::from(w), f64::from(h));
        let _ = context.save();
        rounded_rect_path(context, x, y, w, h, CANVAS_RADIUS);
        context.set_source_rgba(1.0, 1.0, 1.0, 0.025);
        let _ = context.fill();
        rounded_rect_path(context, x + 0.5, y + 0.5, w - 1.0, h - 1.0, CANVAS_RADIUS);
        context.set_source_rgba(1.0, 1.0, 1.0, 0.20);
        context.set_line_width(1.0);
        let _ = context.stroke();
        let _ = context.restore();
    }
}

fn draw_document(context: &cairo::Context, editor: &EditorState, t: ViewTransform, motion: bool) {
    let _ = context.save();
    context.translate(t.offset_x, t.offset_y);
    context.scale(t.scale, t.scale);

    let _ = context.save();
    clip_annotation_content_to_canvas(context, t);
    let composing = editor.composing_text();
    let composed_at = composing
        .as_ref()
        .and(editor.text_session())
        .map(|session| session.index());
    for (index, action) in editor.actions.iter().enumerate() {
        let action = match &composing {
            Some(composing) if Some(index) == composed_at => &composing.action,
            _ => action,
        };
        // Obfuscate and Focus are already part of the picture underneath.
        if matches!(
            action,
            AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
        ) {
            continue;
        }
        draw_annotation_action(context, action);
    }
    if let Some(draft) = editor.draft_action() {
        draw_draft_action(context, &draft);
    }
    let _ = context.restore();

    if motion {
        let _ = context.restore();
        return;
    }
    draw_selection(context, editor, t);
    if editor.selected_tool == Tool::Crop {
        if let Some(rect) = editor.crop_rect {
            draw_crop_overlay(context, t.image_width, t.image_height, rect, true, t.scale);
        }
    }
    let _ = context.restore();
}

fn draw_selection(context: &cairo::Context, editor: &EditorState, t: ViewTransform) {
    let tool = editor.selected_tool;
    let Some(action) = editor.selected_action() else {
        return;
    };
    if matches!(action, AnnotationAction::Text { .. }) {
        if matches!(tool, Tool::Select | Tool::Text) {
            draw_text_selection(context, editor, t);
        }
        return;
    }
    let shown = matches!(tool, Tool::Select | Tool::Arrow)
        || matches!(
            (action, tool),
            (
                AnnotationAction::Box { .. } | AnnotationAction::Circle { .. },
                Tool::Box | Tool::Circle
            ) | (AnnotationAction::Obfuscate { .. }, Tool::Obfuscate)
                | (AnnotationAction::Focus { .. }, Tool::Focus)
                | (AnnotationAction::Number { .. }, Tool::Number)
        );
    if !shown {
        return;
    }
    match action {
        AnnotationAction::Arrow {
            start,
            end,
            stroke_size,
            style,
            control_points,
            color,
            ..
        } => {
            draw_arrow_selection_outline(
                context,
                *start,
                *end,
                *stroke_size,
                *style,
                control_points.clone(),
                t.scale,
            );
            if let Some(handles) = control_points {
                let _ = arrow_handle_centres;
                draw_arrow_control_handles(context, handles.clone(), *color, t.scale);
            }
        }
        AnnotationAction::Line { .. } => {}
        _ => {
            let effect = matches!(
                action,
                AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
            );
            let padding = if effect {
                0.0
            } else {
                selection_hit_padding_for_scale(t.scale)
            };
            if let Some(bounds) = action_bounds_with_padding(action, padding) {
                if !matches!(
                    action,
                    AnnotationAction::Box { .. } | AnnotationAction::Circle { .. }
                ) {
                    draw_selection_outline(context, bounds, t.scale);
                }
                let handles = action_resize_handles(action);
                if !handles.is_empty() {
                    draw_selection_handles(context, &handles, editor.select_resize_handle, t.scale);
                }
                if let Some((_, tip)) = editor.number_tail_handle() {
                    draw_pointer_handle(context, tip, t.scale);
                }
            }
        }
    }
}

/// The selected block's box and handles, with the caret while it is open.
fn draw_text_selection(context: &cairo::Context, editor: &EditorState, t: ViewTransform) {
    let Some(index) = editor.text_target() else {
        return;
    };
    let composing = editor.composing_text();
    let action = match &composing {
        Some(composing) => Some(&composing.action),
        None => editor.actions.get(index),
    };
    let (Some(action @ AnnotationAction::Text { color, shape, .. }), Some(session)) =
        (action, editor.text_session())
    else {
        // Selected, not open: only the box and handles.
        if let Some(block) = editor.text_block(index) {
            draw_text_chrome(context, &block, t.scale);
        }
        return;
    };
    let Some(block) = TextBlock::of(action) else {
        return;
    };
    let ink = text_ink(*color, *shape);
    draw_text_chrome(context, &block, t.scale);
    let (selection, caret) = match &composing {
        Some(composing) => {
            draw_preedit_underline(context, &block, composing.range, ink, t.scale);
            ((0, 0), composing.caret)
        }
        None => (session.selection(), session.caret()),
    };
    draw_text_caret(
        context,
        &block,
        selection,
        session.caret_visible.then_some(caret),
        ink,
        t.scale,
    );
}
