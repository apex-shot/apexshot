//! Canvas pointer and keyboard gestures. They follow the GTK editor's press,
//! drag and release handlers and drive the same document operations.

use rune::{Key, Mods};

use super::RuneImageEditorState;
use crate::capture::editor::color::{
    selection_handle_hit_radius_for_scale, selection_hit_padding_for_scale,
};
use crate::capture::editor::render::{cursor_position_for_text_point, text_action_bounds};
use crate::capture::editor::selection::{
    action_contains_point_with_padding, action_resize_handle_at_point_with_radius,
};
use crate::capture::editor::state::{normalize_pasted_line_endings, EditorState};
use crate::capture::editor::types::{
    AnnotationAction, ArrowStyle, FontSettings, FontStyle, MoveHandle, Point, TextAlignment,
    TextDecoration, Tool, ViewTransform,
};

const MOVE_HANDLE_RADIUS: f64 = 10.0;
const RESIZE_HANDLE_SIZE: f64 = 18.0;
/// An arrow drag shorter than this is a click, not a new arrow.
const ARROW_CLICK_NOOP: f64 = 3.0;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum Gesture {
    #[default]
    None,
    Draw {
        start: (f64, f64),
    },
    Move,
    ArrowHandle(usize),
    TextBox,
    Crop,
}

fn scratch() -> Option<cairo::Context> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
    cairo::Context::new(&surface).ok()
}

/// Bounds of a committed text action, for its drag handles.
fn committed_text_bounds(
    editor: &EditorState,
    index: usize,
) -> Option<crate::capture::editor::types::TextEditBounds> {
    let AnnotationAction::Text {
        position,
        text,
        font,
        max_width,
        ..
    } = editor.actions.get(index)?
    else {
        return None;
    };
    let width = max_width
        .unwrap_or_else(|| (editor.base_image.width() as f64 - position.x).max(font.size * 1.8));
    Some(text_action_bounds(
        &scratch()?,
        *position,
        text,
        font,
        Some(width),
    ))
}

fn text_handle_at(
    bounds: &crate::capture::editor::types::TextEditBounds,
    t: ViewTransform,
    view: Point,
) -> (Option<MoveHandle>, bool) {
    let handle = bounds.move_handles.iter().find_map(|(handle, center)| {
        let at = t.image_to_view(*center);
        ((view.x - at.x).hypot(view.y - at.y) < MOVE_HANDLE_RADIUS * 1.5).then(|| handle.clone())
    });
    let resize = bounds.resize_handle.as_ref().is_some_and(|(_, center)| {
        let at = t.image_to_view(*center);
        (view.x - at.x).abs() < RESIZE_HANDLE_SIZE * 1.5
            && (view.y - at.y).abs() < RESIZE_HANDLE_SIZE * 1.5
    });
    (handle, resize)
}

fn start_text_drag(editor: &mut EditorState, at: Point, handle: Option<MoveHandle>, resize: bool) {
    editor.active_text_is_dragging = true;
    editor.active_text_drag_handle = handle;
    editor.active_text_drag_start = Some(at);
    editor.active_text_drag_start_bounds = editor.active_text_bounds.as_ref().map(|b| b.rect);
    editor.active_text_is_resizing = resize;
}

/// A selected arrow needs control points before its handles can be grabbed.
fn ensure_arrow_handles(editor: &mut EditorState) -> bool {
    let Some(index) = editor.selected_action_index else {
        return false;
    };
    let Some(AnnotationAction::Arrow {
        style,
        control_points,
        start,
        end,
        ..
    }) = editor.actions.get_mut(index)
    else {
        return false;
    };
    if control_points.is_none() {
        *control_points = Some(match style {
            ArrowStyle::Curved | ArrowStyle::Double => {
                let mid = Point {
                    x: (start.x + end.x) / 2.0,
                    y: (start.y + end.y) / 2.0,
                };
                vec![*start, mid, *end]
            }
            _ => vec![*start, *end],
        });
    }
    true
}

/// Brings the toolbar values in line with the object just selected.
fn adopt_selection_style(editor: &mut EditorState) {
    if let Some(color) = editor.selected_action_color() {
        editor.selected_color = color;
    }
    if let Some(size) = editor.selected_text_action_size() {
        editor.text_size = size;
    }
    if let Some(size) = editor.selected_action_stroke_size() {
        editor.stroke_size = size;
    }
    if let Some(family) = editor.selected_text_font_family() {
        editor.text_font_family = family;
    }
    if let Some(AnnotationAction::Obfuscate { method, amount, .. }) = editor.selected_action() {
        let (method, amount) = (*method, *amount);
        editor.obfuscate_method = method;
        editor.set_current_obfuscate_amount(amount);
    }
}

pub(super) fn commit_text(editor: &mut EditorState) {
    if editor.active_text_input.is_none() {
        return;
    }
    if let Some(action) = editor.commit_text_input() {
        editor.push_action(action);
    }
}

impl RuneImageEditorState {
    fn view_point(x: f32, y: f32) -> Point {
        Point {
            x: f64::from(x),
            y: f64::from(y),
        }
    }

    pub(super) fn pointer_down(&mut self, x: f32, y: f32, clicks: u32) {
        if self.sample_fill_color(x, y) {
            return;
        }
        self.close_menu();
        self.gesture = Gesture::None;
        let Some(t) = self.view_transform() else {
            return;
        };
        let view = Self::view_point(x, y);
        let Some(editor) = &mut self.editor else {
            return;
        };
        let at = t.view_to_image_clamped(view);

        // An open text box takes its own presses before any tool does.
        if let Some(bounds) = editor.active_text_bounds.clone() {
            let (handle, resize) = text_handle_at(&bounds, t, view);
            if handle.is_some() || resize {
                let resize = handle.is_none() && resize;
                start_text_drag(editor, at, handle, resize);
                self.gesture = Gesture::TextBox;
                return;
            }
            let rect = bounds.rect;
            let inside = at.x >= f64::from(rect.x)
                && at.x <= f64::from(rect.x + rect.width)
                && at.y >= f64::from(rect.y)
                && at.y <= f64::from(rect.y + rect.height);
            if inside {
                if let (Some(input), Some(context)) = (editor.active_text_input.as_ref(), scratch())
                {
                    let font = FontSettings {
                        family: editor.text_font_family.clone(),
                        size: editor.text_pixel_size(),
                        style: FontStyle::Normal,
                        decoration: TextDecoration::None,
                        alignment: TextAlignment::Left,
                    };
                    let cursor =
                        cursor_position_for_text_point(&context, &bounds, &input.text, &font, at);
                    editor.set_text_cursor_position(cursor);
                }
                return;
            }
            commit_text(editor);
            if editor.selected_tool == Tool::Text {
                self.refresh_preview();
                return;
            }
        }

        let tool = editor.selected_tool;
        if tool != Tool::Crop && !t.contains_view(view) {
            editor.clear_selection();
            return;
        }
        match tool {
            Tool::Crop => {
                editor.begin_crop_drag_in_view(view, t);
                self.gesture = Gesture::Crop;
            }
            Tool::Select => {
                if let Some((handle, _)) = editor.arrow_handle_in_view(view, t) {
                    editor.arrow_control_dragging = Some(handle);
                    editor.arrow_editing_controls = true;
                    self.gesture = Gesture::ArrowHandle(handle);
                    return;
                }
                editor.select_action_at_point_with_scale(at, t.scale);
                editor.arrow_editing_controls = ensure_arrow_handles(editor);
                if clicks >= 2 && editor.begin_editing_selected_text() {
                    return;
                }
                adopt_selection_style(editor);
                if editor.begin_select_drag_with_scale(at, t.scale) {
                    self.gesture = Gesture::Move;
                }
            }
            Tool::Text => {
                let hit = editor.actions.iter().rposition(|action| {
                    matches!(action, AnnotationAction::Text { .. })
                        && action_contains_point_with_padding(action, at, 0.0)
                });
                let selected_box = editor
                    .selected_action_index
                    .and_then(|index| committed_text_bounds(editor, index));
                if let Some(bounds) = selected_box {
                    let (handle, resize) = text_handle_at(&bounds, t, view);
                    if handle.is_some() || resize {
                        editor.begin_history_interaction();
                        editor.active_text_bounds = Some(bounds);
                        start_text_drag(editor, at, handle, resize);
                        self.gesture = Gesture::TextBox;
                        return;
                    }
                }
                if let Some(index) = hit {
                    editor.selected_action_index = Some(index);
                    adopt_selection_style(editor);
                    if clicks >= 2 {
                        editor.begin_editing_selected_text();
                    } else {
                        editor.select_drag_anchor = Some(at);
                        editor.select_resize_handle = None;
                        self.gesture = Gesture::Move;
                    }
                } else {
                    editor.selected_action_index = None;
                    let width = (editor.text_pixel_size() * 3.2).max(220.0);
                    let height = (editor.text_pixel_size() * 1.45 + 16.0).max(44.0);
                    editor.begin_text_input(at, width, height);
                }
            }
            Tool::Number => {
                if !editor.select_number_action_at_point_with_scale(at, t.scale) {
                    editor.add_number_marker(at);
                    self.refresh_preview();
                } else {
                    editor.select_drag_anchor = Some(at);
                    editor.select_resize_handle = None;
                    self.gesture = Gesture::Move;
                }
            }
            Tool::Arrow => {
                let selected_arrow = matches!(
                    editor.selected_action(),
                    Some(AnnotationAction::Arrow { .. })
                );
                if selected_arrow {
                    if let Some((handle, _)) = editor.arrow_handle_in_view(view, t) {
                        editor.arrow_control_dragging = Some(handle);
                        editor.arrow_editing_controls = true;
                        self.gesture = Gesture::ArrowHandle(handle);
                        return;
                    }
                    let on_body = editor
                        .selected_action()
                        .is_some_and(|action| action_contains_point_with_padding(action, at, 8.0));
                    if on_body {
                        editor.select_drag_anchor = Some(at);
                        editor.select_resize_handle = None;
                        self.gesture = Gesture::Move;
                        return;
                    }
                    editor.selected_action_index = None;
                    editor.arrow_editing_controls = false;
                }
                if editor.select_action_at_point_with_scale(at, t.scale) {
                    if ensure_arrow_handles(editor) {
                        editor.arrow_editing_controls = true;
                        editor.select_drag_anchor = Some(at);
                        editor.select_resize_handle = None;
                        self.gesture = Gesture::Move;
                        return;
                    }
                    editor.selected_action_index = None;
                }
                self.begin_stroke(at, view);
            }
            Tool::Box | Tool::Circle | Tool::Obfuscate => {
                let matches_tool = |action: &AnnotationAction| {
                    matches!(
                        (action, tool),
                        (AnnotationAction::Box { .. }, Tool::Box)
                            | (AnnotationAction::Circle { .. }, Tool::Circle)
                            | (AnnotationAction::Obfuscate { .. }, Tool::Obfuscate)
                    )
                };
                let padding = selection_hit_padding_for_scale(t.scale);
                let radius = selection_handle_hit_radius_for_scale(t.scale);
                if let Some(selected) = editor.selected_action().filter(|a| matches_tool(a)) {
                    let handle = action_resize_handle_at_point_with_radius(selected, at, radius);
                    if handle.is_some() || action_contains_point_with_padding(selected, at, padding)
                    {
                        editor.select_resize_handle = handle;
                        editor.select_drag_anchor = Some(at);
                        self.gesture = Gesture::Move;
                        return;
                    }
                }
                editor.selected_action_index = None;
                editor.select_drag_anchor = None;
                let hit = editor.actions.iter().rposition(|action| {
                    matches_tool(action) && action_contains_point_with_padding(action, at, padding)
                });
                if let Some(index) = hit {
                    editor.selected_action_index = Some(index);
                    adopt_selection_style(editor);
                    editor.select_resize_handle = action_resize_handle_at_point_with_radius(
                        &editor.actions[index],
                        at,
                        radius,
                    );
                    editor.select_drag_anchor = Some(at);
                    self.gesture = Gesture::Move;
                    return;
                }
                self.begin_stroke(at, view);
            }
            Tool::Pen | Tool::Highlighter | Tool::Line | Tool::Focus => self.begin_stroke(at, view),
            Tool::Background => {}
        }
    }

    fn begin_stroke(&mut self, at: Point, view: Point) {
        if let Some(editor) = &mut self.editor {
            editor.begin_drag(at);
            self.gesture = Gesture::Draw {
                start: (view.x, view.y),
            };
        }
    }

    pub(super) fn pointer_move(&mut self, x: f32, y: f32, shift: bool) {
        let Some(t) = self.view_transform() else {
            return;
        };
        let view = Self::view_point(x, y);
        let gesture = self.gesture;
        let posed = self.pose_active();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut recompose = false;
        match gesture {
            Gesture::None => return,
            Gesture::Crop => editor.update_crop_drag(t.view_to_image_clamped(view), shift),
            Gesture::ArrowHandle(handle) => {
                // The middle handle may bend the arrow past the picture.
                let at = if handle == 1 {
                    t.view_to_image(view)
                } else {
                    t.view_to_image_clamped(view)
                };
                editor.move_arrow_control_handle(handle, at);
                recompose = posed;
            }
            Gesture::Move => {
                if editor.update_select_drag(t.view_to_image_clamped(view)) {
                    if editor.select_drag_effect_dirty {
                        editor.select_drag_effect_dirty = false;
                        // The render thread redoes the effect as it moves.
                        self.effects_live = true;
                        recompose = true;
                    }
                    recompose |= posed;
                }
            }
            Gesture::TextBox => drag_text_box(editor, t.view_to_image(view)),
            Gesture::Draw { .. } => {
                editor.drag_shift_active = shift;
                editor.update_drag(t.view_to_image(view));
            }
        }
        if recompose {
            self.request_preview();
        }
    }

    pub(super) fn pointer_up(&mut self, x: f32, y: f32, cancelled: bool) {
        let gesture = std::mem::take(&mut self.gesture);
        let Some(t) = self.view_transform() else {
            return;
        };
        let Some(editor) = &mut self.editor else {
            return;
        };
        match gesture {
            Gesture::None => return,
            Gesture::Crop => {
                editor.end_crop_drag();
                return;
            }
            Gesture::ArrowHandle(_) => editor.finalize_arrow_interaction_cleanup(),
            Gesture::Move => {
                let effect = editor.end_select_drag_without_rebuild_and_check_effect();
                if effect || std::mem::take(&mut self.effects_live) {
                    editor.rebuild_effect_layer();
                }
                self.effects_live = false;
            }
            Gesture::TextBox => release_text_box(editor),
            Gesture::Draw { start } => {
                let moved = (f64::from(x) - start.0).hypot(f64::from(y) - start.1);
                if cancelled {
                    editor.clear_drag();
                } else if editor.selected_tool == Tool::Arrow
                    && editor.selected_action_index.is_none()
                    && moved < ARROW_CLICK_NOOP
                {
                    editor.finalize_arrow_interaction_cleanup();
                } else {
                    let view = Self::view_point(x, y);
                    if t.contains_view(view) {
                        editor.update_drag(t.view_to_image_clamped(view));
                    }
                    if let Some(action) = editor.finalize_drag_action() {
                        let effect = EditorState::action_requires_effect_rebuild(&action);
                        editor.push_action(action);
                        if effect {
                            editor.rebuild_effect_layer();
                        }
                    } else {
                        editor.clear_drag();
                    }
                }
            }
        }
        self.refresh_preview();
    }

    pub(super) fn text_edit_active(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.active_text_input.is_some())
    }

    pub(super) fn commit_text_edit(&mut self) {
        if let Some(editor) = &mut self.editor {
            commit_text(editor);
        }
        self.refresh_preview();
    }

    /// Ctrl+V or Shift+Insert into the open text box.
    pub(super) fn paste_text(&mut self, text: &str) {
        if self.motion.active()
            || self.modals.is_open()
            || self.upscale.is_some()
            || self.busy_exporting()
        {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.active_text_input.is_none() {
            return;
        }
        editor.insert_text_input_str(&normalize_pasted_line_endings(text));
        editor.fit_active_text_to_layout();
        editor.reset_text_cursor_blink();
    }

    /// Typing into the open text box. Returns false for keys it leaves alone.
    pub(super) fn text_key(&mut self, key: &Key, mods: Mods) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor.active_text_input.is_none() {
            return false;
        }
        match key {
            Key::Escape => {
                editor.cancel_text_input();
                return true;
            }
            Key::Enter => editor.add_text_input_char('\n'),
            Key::Backspace => editor.delete_text_input_char(),
            Key::Delete => editor.delete_text_input_char_forward(),
            Key::Left => editor.move_cursor_left(),
            Key::Right => editor.move_cursor_right(),
            Key::Home => editor.move_cursor_to_line_start(),
            Key::End => editor.move_cursor_to_line_end(),
            Key::Text(text) if !mods.cmd => editor.insert_text_input_str(text),
            _ => return false,
        }
        editor.fit_active_text_to_layout();
        editor.reset_text_cursor_blink();
        true
    }
}

/// Moves or resizes the text box, keeping the text inside it.
fn drag_text_box(editor: &mut EditorState, at: Point) {
    let Some(start) = editor.active_text_drag_start else {
        return;
    };
    let handle = editor.active_text_drag_handle.clone();
    let start_bounds = editor.active_text_drag_start_bounds;
    let resizing = editor.active_text_is_resizing;
    let image_width = editor.base_image.width() as i32;
    let image_height = editor.base_image.height() as i32;
    let (dx, dy) = (at.x - start.x, at.y - start.y);
    let min_width = if editor.active_text_input.is_none() && !resizing {
        editor.committed_text_min_width()
    } else {
        50.0
    };
    if let (Some(bounds), Some(from)) = (editor.active_text_bounds.as_mut(), start_bounds) {
        let min_height = 44.0;
        let max_width = f64::from(image_width - from.x).max(min_width);
        if resizing {
            let max_height = f64::from(image_height - from.y).max(min_height);
            bounds.rect.x = from.x;
            bounds.rect.y = from.y;
            bounds.rect.width = (f64::from(from.width) + dx)
                .clamp(min_width, max_width)
                .round() as i32;
            bounds.rect.height = (f64::from(from.height) + dy)
                .clamp(min_height, max_height)
                .round() as i32;
        } else {
            match handle {
                Some(MoveHandle::Left) => {
                    let right = from.x + from.width;
                    let x =
                        (from.x + dx.round() as i32).clamp(0, (right - min_width as i32).max(0));
                    bounds.rect.x = x;
                    bounds.rect.width = (right - x).max(min_width as i32);
                    bounds.rect.y = from.y;
                    bounds.rect.height = from.height;
                }
                Some(MoveHandle::Right) => {
                    bounds.rect.x = from.x;
                    bounds.rect.y = from.y;
                    bounds.rect.height = from.height;
                    bounds.rect.width = (f64::from(from.width) + dx)
                        .clamp(min_width, max_width)
                        .round() as i32;
                }
                None => {}
            }
        }
        bounds.rect.x = bounds
            .rect
            .x
            .clamp(0, (image_width - bounds.rect.width).max(0));
        bounds.rect.y = bounds
            .rect
            .y
            .clamp(0, (image_height - bounds.rect.height).max(0));
        bounds.sync_handles();
    }
    if editor.active_text_input.is_some() {
        if resizing {
            editor.fit_active_text_to_layout_preserving_box();
        } else {
            editor.fit_active_text_height_only();
        }
    } else if !resizing {
        editor.fit_committed_text_height_only();
    }
}

fn release_text_box(editor: &mut EditorState) {
    let resized = editor.active_text_is_resizing;
    editor.active_text_is_dragging = false;
    editor.active_text_drag_handle = None;
    editor.active_text_drag_start = None;
    editor.active_text_drag_start_bounds = None;
    editor.active_text_is_resizing = false;
    if editor.active_text_input.is_some() {
        if resized {
            editor.fit_active_text_to_layout_preserving_box();
        } else {
            editor.fit_active_text_to_layout_preserving_font_size();
        }
        return;
    }
    let (Some(bounds), Some(index)) = (
        editor.active_text_bounds.take(),
        editor.selected_action_index,
    ) else {
        return;
    };
    if let Some(AnnotationAction::Text {
        position,
        font,
        max_width,
        ..
    }) = editor.actions.get_mut(index)
    {
        position.x = f64::from(bounds.rect.x);
        position.y = f64::from(bounds.rect.y) + font.size + 8.0;
        *max_width = Some(f64::from(bounds.rect.width));
    }
    editor.finish_history_interaction();
}
