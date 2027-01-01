//! The pointer over the canvas. The shape comes from the GTK editor's rules,
//! including the pen's dot and the highlighter's block.

use rune::{Cursor, CursorImage};

use super::interaction::{number_tail_at, text_at, text_handle_at};
use super::RuneImageEditorState;
use crate::capture::editor::render::{cairo_argb_to_rgba_image, TextHandle};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{Point, Tool, ViewTransform};
use crate::capture::editor::window::cursor::{
    create_highlighter_cursor_surface, create_pen_cursor_surface, cursor_name_for_view_point,
    highlighter_cursor_height_for_view, DEFAULT_HIGHLIGHTER_CURSOR_SIZE,
};

/// The margin GTK leaves around its drawn cursors.
const PAD: f64 = 6.0;

fn named(name: &str) -> Cursor {
    match name {
        "text" => Cursor::Text,
        "crosshair" => Cursor::Crosshair,
        "grab" => Cursor::Grab,
        "grabbing" => Cursor::Grabbing,
        "move" => Cursor::Move,
        "ns-resize" => Cursor::ResizeNs,
        "ew-resize" => Cursor::ResizeEw,
        "nwse-resize" | "nw-resize" | "se-resize" => Cursor::ResizeNwse,
        "nesw-resize" | "ne-resize" | "sw-resize" => Cursor::ResizeNesw,
        _ => Cursor::Default,
    }
}

fn image(mut surface: cairo::ImageSurface, hot_x: f64) -> Option<Cursor> {
    surface.flush();
    let (width, height) = (surface.width() as u32, surface.height() as u32);
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let rgba = cairo_argb_to_rgba_image(width, height, stride, data.as_ref()).into_raw();
    let hot = [
        (f64::from(width) * hot_x) as u32,
        (f64::from(height) * 0.5) as u32,
    ];
    CursorImage::rgba(width, height, &rgba, hot, 1.0).map(Cursor::Image)
}

fn pen(editor: &EditorState, t: ViewTransform) -> Option<Cursor> {
    let size = editor.stroke_size * editor.annotation_scale() * t.scale;
    let color = editor.selected_color;
    image(
        create_pen_cursor_surface(size, (color.r, color.g, color.b, 1.0))?,
        0.5,
    )
}

/// Sized to the text under the pointer when the highlighter is detecting it.
fn highlighter(editor: &EditorState, at: Point, t: ViewTransform) -> Option<Cursor> {
    use crate::capture::editor::pen_weight::HighlighterMode;
    let height = editor
        .locked_highlighter_stroke_size
        .or_else(|| match editor.highlighter_mode {
            HighlighterMode::Freehand => Some(editor.stroke_size * editor.annotation_scale()),
            HighlighterMode::TextAware => editor
                .text_detector
                .lock()
                .ok()
                .filter(|detector| detector.is_ready())
                .and_then(|detector| detector.best_text_height_at_point(at)),
        });
    let height = height.map_or(DEFAULT_HIGHLIGHTER_CURSOR_SIZE * t.scale, |height| {
        height * t.scale
    });
    let height = highlighter_cursor_height_for_view(height, 1.0);
    let surface = create_highlighter_cursor_surface(height, (0.0, 0.0, 0.0, 0.4))?;
    let hot_x = ((height + PAD * 2.0) * 0.35 / (height + PAD * 2.0)).clamp(0.0, 1.0);
    image(surface, hot_x)
}

/// Over a block: its handles, its letters, or the rim that drags it.
fn text_cursor(
    editor: &EditorState,
    t: ViewTransform,
    view: Point,
    at: Option<Point>,
) -> Option<Cursor> {
    if let Some((_, handle)) = text_handle_at(editor, t, view) {
        return Some(match handle {
            TextHandle::Left | TextHandle::Right => Cursor::ResizeEw,
            TextHandle::Scale => Cursor::ResizeNwse,
            TextHandle::Tail => Cursor::Crosshair,
        });
    }
    let at = at?;
    if let Some(block) = editor
        .text_session()
        .and_then(|session| editor.text_block(session.index()))
    {
        if block.content().contains(at) {
            return Some(Cursor::Text);
        }
        if block.contains(at, 6.0 / t.scale.max(0.01)) {
            return Some(Cursor::Move);
        }
    }
    text_at(editor, at)?;
    // The text tool types into a block on a click; Select only moves it.
    Some(if editor.selected_tool == Tool::Text {
        Cursor::Text
    } else {
        Cursor::Move
    })
}

impl RuneImageEditorState {
    fn cursor_at(&self, x: f32, y: f32) -> Cursor {
        if self.space_held {
            return Cursor::Grab;
        }
        if self.sampling_fill() {
            return Cursor::Crosshair;
        }
        let (Some(editor), Some(t)) = (self.editor.as_ref(), self.view_transform()) else {
            return Cursor::Default;
        };
        let view = Point {
            x: f64::from(x),
            y: f64::from(y),
        };
        let tool = editor.selected_tool;
        let inside = t.contains_view(view);
        let at = t.view_to_image_clamped(view);
        if inside {
            match tool {
                Tool::Pen => return pen(editor, t).unwrap_or(Cursor::Crosshair),
                Tool::Highlighter => {
                    return highlighter(editor, at, t).unwrap_or(Cursor::Crosshair)
                }
                _ => {}
            }
        }
        if matches!(tool, Tool::Number | Tool::Select) && number_tail_at(editor, t, view).is_some()
        {
            return Cursor::Crosshair;
        }
        if matches!(tool, Tool::Text | Tool::Select) {
            if let Some(cursor) = text_cursor(editor, t, view, inside.then_some(at)) {
                return cursor;
            }
        }
        named(cursor_name_for_view_point(editor, t, view))
    }

    /// Returns whether the pointer's shape changed.
    pub(super) fn hover(&mut self, x: f32, y: f32) -> bool {
        self.pointer = [x, y];
        let cursor = self.cursor_at(x, y);
        let changed = cursor != self.cursor;
        self.cursor = cursor;
        // The eyedropper's readout follows every move.
        self.track_sample(x, y) || changed
    }

    /// Re-reads the shape after a tool or selection change under a still pointer.
    pub(super) fn refresh_cursor(&mut self) {
        let [x, y] = self.pointer;
        self.cursor = self.cursor_at(x, y);
    }
}
