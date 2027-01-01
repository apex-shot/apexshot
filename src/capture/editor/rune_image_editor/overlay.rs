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

    /// A tilted or zoomed still bakes its annotations into the card, so the
    /// canvas shows them only once the worker has drawn them.
    pub(super) fn pose_active(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| !editor.static_image_transform.is_identity())
    }

    /// Maps screenshot pixels to canvas points, as the GTK canvas does.
    pub(super) fn view_transform(&self) -> Option<ViewTransform> {
        let (x, y, width, _) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        let pose = self.transform();
        // Motion's camera moves on its own; only a still's pose is drawn on.
        if !pose.is_identity() && self.motion.active() {
            return None;
        }
        let layout = editor.background_layout_for(&editor.working_image);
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
        let editor = self.editor.as_ref()?;
        // A played frame holds everything itself.
        if self.motion.live() {
            return None;
        }
        let titles = self.motion.titles();
        let posed = !self.transform().is_identity();
        let filled = editor.background_style != BackgroundStyle::None;
        // A posed still's chrome is drawn over the card below.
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
                    draw_posed_chrome(&context, editor, t);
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
                        self.draw_new_text_drag(&context, editor, t);
                        self.draw_new_marker_drag(&context, editor, t);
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
        let image = crate::capture::editor::render::cairo_argb_to_rgba_image(
            width as u32,
            height as u32,
            stride,
            data.as_ref(),
        );
        self.overlay
            .set(width as u32, height as u32, image.into_raw());
        Some(&self.overlay)
    }

    /// The marker a press is about to place, with the pointer being pulled.
    fn draw_new_marker_drag(
        &self,
        context: &cairo::Context,
        editor: &EditorState,
        t: ViewTransform,
    ) {
        let super::interaction::Gesture::Number { press, now } = self.gesture else {
            return;
        };
        let point = |at: (f64, f64)| {
            t.view_to_image_clamped(crate::capture::editor::types::Point { x: at.0, y: at.1 })
        };
        let marker = if super::interaction::dragged_pointer(press, now) {
            editor.number_marker(point(now), Some(point(press)))
        } else {
            editor.number_marker(point(press), None)
        };
        let _ = context.save();
        context.translate(t.offset_x, t.offset_y);
        context.scale(t.scale, t.scale);
        draw_annotation_action(context, &marker);
        let _ = context.restore();
    }

    /// The box, or a callout's pointer, being dragged out for a new block.
    fn draw_new_text_drag(&self, context: &cairo::Context, editor: &EditorState, t: ViewTransform) {
        let Some(super::interaction::TextDrag::Create { press, now }) = &self.text_drag else {
            return;
        };
        let _ = context.save();
        context.new_path();
        if editor.text_shape == TextShapeKind::Callout {
            context.move_to(press.x, press.y);
            context.line_to(now.x, now.y);
        } else {
            let height = editor.text_pixel_size() * 1.5 * t.scale;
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

/// The selection and the text caret of a posed still, each corner carried
/// through the pose so they sit on the tilted card.
fn draw_posed_chrome(context: &cairo::Context, editor: &EditorState, t: ViewTransform) {
    use crate::capture::editor::types::Point;
    let outline = |corners: [Point; 4]| {
        context.new_path();
        for (i, corner) in corners.iter().enumerate() {
            let at = t.image_to_view(*corner);
            if i == 0 {
                context.move_to(at.x, at.y);
            } else {
                context.line_to(at.x, at.y);
            }
        }
        context.close_path();
    };
    let box_of = |x: f64, y: f64, w: f64, h: f64| {
        [
            Point { x, y },
            Point { x: x + w, y },
            Point { x: x + w, y: y + h },
            Point { x, y: y + h },
        ]
    };
    let _ = context.save();
    let open = editor.text_session().map(|session| session.index());
    let bounds = match (open, editor.selected_action()) {
        (Some(index), _) => editor.text_block(index).map(|block| {
            let frame = block.frame();
            box_of(frame.x, frame.y, frame.w, frame.h)
        }),
        (None, Some(action)) => action_bounds_with_padding(action, 2.0).map(|rect| {
            box_of(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            )
        }),
        _ => None,
    };
    if let Some(corners) = bounds {
        outline(corners);
        context.set_source_rgba(1.0, 1.0, 1.0, 0.7);
        context.set_line_width(3.0);
        let _ = context.stroke_preserve();
        context.set_source_rgba(0.24, 0.51, 0.96, 1.0);
        context.set_line_width(1.5);
        let _ = context.stroke();
    }
    if let (Some(session), Some(index)) = (editor.text_session(), open) {
        let composing = editor.composing_text();
        let block = match &composing {
            Some(composing) => TextBlock::of(&composing.action),
            None => editor.text_block(index),
        };
        let caret = composing.map_or(session.caret(), |composing| composing.caret);
        if let (Some(block), true) = (block, session.caret_visible) {
            let (x, top, height) = block.caret(caret);
            let (a, b) = (
                t.image_to_view(Point { x, y: top }),
                t.image_to_view(Point { x, y: top + height }),
            );
            context.new_path();
            context.move_to(a.x, a.y);
            context.line_to(b.x, b.y);
            context.set_source_rgba(0.24, 0.51, 0.96, 1.0);
            context.set_line_width(2.0);
            let _ = context.stroke();
        }
    }
    let _ = context.restore();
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
