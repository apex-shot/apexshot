//! The layer drawn over the composed picture: annotations, the one being drawn,
//! selection chrome, the text box, crop and the transparent frame's edge. It
//! uses the GTK canvas's own drawing functions, so both editors look alike and
//! a gesture repaints only this layer.

use rune::Pixels;

use super::RuneImageEditorState;
use crate::capture::editor::color::selection_hit_padding_for_scale;
use crate::capture::editor::render::{
    arrow_handle_centres, clip_annotation_content_to_canvas, draw_active_text_input,
    draw_annotation_action, draw_arrow_control_handles, draw_arrow_selection_outline,
    draw_crop_overlay, draw_draft_action, draw_selection_handles, draw_selection_outline,
    draw_text_edit_border, draw_text_edit_handles, rounded_rect_path, text_action_bounds,
};
use crate::capture::editor::selection::{action_bounds_with_padding, action_resize_handles};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{
    AnnotationAction, BackgroundStyle, FontSettings, FontStyle, TextAlignment, TextDecoration,
    Tool, ViewTransform,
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

    /// A tilted or zoomed still bakes its annotations into the card, and the
    /// canvas cannot be drawn on.
    pub(super) fn pose_active(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| !editor.static_image_transform.is_identity())
    }

    /// Maps screenshot pixels to canvas points, as the GTK canvas does.
    pub(super) fn view_transform(&self) -> Option<ViewTransform> {
        let (x, y, width, _) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        if !self.transform().is_identity() {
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
        if posed && titles.is_none() && !self.motion.active() && filled {
            return None;
        }
        let width = self.canvas_size[0].round().max(1.0) as i32;
        let height = self.canvas_size[1].round().max(1.0) as i32;
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
        {
            let context = cairo::Context::new(&surface).ok()?;
            // Motion keeps the frame's outline while the card is posed.
            if !posed || self.motion.active() || !filled {
                self.draw_frame_edge(&context, editor);
            }
            if !posed {
                if let Some(mut t) = self.view_transform() {
                    if let Some(fit) = self.motion.card_fit(self.title_scene()) {
                        t.offset_x = t.offset_x * fit.scale + fit.x;
                        t.offset_y = t.offset_y * fit.scale + fit.y;
                        t.scale *= fit.scale;
                    }
                    draw_document(&context, editor, t, self.motion.active());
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
    let editing = editor
        .active_text_input
        .as_ref()
        .and(editor.selected_action_index);
    let _ = context.save();
    context.translate(t.offset_x, t.offset_y);
    context.scale(t.scale, t.scale);

    let _ = context.save();
    clip_annotation_content_to_canvas(context, t);
    for (index, action) in editor.actions.iter().enumerate() {
        // Obfuscate and Focus are already part of the picture underneath.
        if Some(index) == editing
            || matches!(
                action,
                AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
            )
        {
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
    draw_text_box(context, editor, t);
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
    if let AnnotationAction::Text {
        position,
        text,
        font,
        max_width,
        ..
    } = action
    {
        if matches!(tool, Tool::Select | Tool::Text) && editor.active_text_bounds.is_none() {
            let width =
                max_width.unwrap_or_else(|| (t.image_width - position.x).max(font.size * 1.8));
            let mut bounds = text_action_bounds(context, *position, text, font, Some(width));
            bounds.sync_handles();
            draw_text_edit_border(context, &bounds, t.scale);
            draw_text_edit_handles(context, &bounds, None, t.scale);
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
            }
        }
    }
}

fn draw_text_box(context: &cairo::Context, editor: &EditorState, t: ViewTransform) {
    let Some(bounds) = editor.active_text_bounds.as_ref() else {
        return;
    };
    let mut bounds = bounds.clone();
    bounds.sync_handles();
    if let Some(input) = editor.active_text_input.as_ref() {
        let font = FontSettings {
            family: editor.text_font_family.clone(),
            size: editor.text_size,
            style: FontStyle::Normal,
            decoration: TextDecoration::None,
            alignment: TextAlignment::Left,
        };
        draw_active_text_input(
            context,
            &bounds,
            &input.text,
            input.cursor_position,
            input.cursor_visible,
            input.color,
            &font,
        );
    }
    draw_text_edit_border(context, &bounds, t.scale);
    draw_text_edit_handles(
        context,
        &bounds,
        editor.active_text_drag_handle.clone(),
        t.scale,
    );
}
