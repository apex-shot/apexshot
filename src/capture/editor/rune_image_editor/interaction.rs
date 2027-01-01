//! Canvas pointer and keyboard gestures. They follow the GTK editor's press,
//! drag and release handlers and drive the same document operations.

use rune::{Ime, Key, Mods};

use super::RuneImageEditorState;
use crate::capture::editor::color::{
    selection_handle_hit_radius_for_scale, selection_hit_padding_for_scale,
};
use crate::capture::editor::render::{text_handles, TextBlock, TextHandle};
use crate::capture::editor::selection::{
    action_contains_point_with_padding, action_resize_handle_at_point_with_radius,
};
use crate::capture::editor::state::{CaretMove, EditorState};
use crate::capture::editor::types::{
    AnnotationAction, ArrowStyle, FontStyle, Point, TextShapeKind, Tool, ViewTransform,
};

/// How close, on screen, a press must be to grab a text handle.
const TEXT_HANDLE_REACH: f64 = 11.0;
/// A press that moves less than this on screen is a click.
const TEXT_CLICK_SLOP: f64 = 4.0;
/// A drag this long on screen asks for a width, or leads a callout's pointer.
const TEXT_DRAG_LENGTH: f64 = 24.0;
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
    /// See [`TextDrag`].
    Text,
    /// A marker is placed on release, so a drag can pull its pointer out.
    /// Both points are on screen.
    Number {
        press: (f64, f64),
        now: (f64, f64),
    },
    NumberTail(usize),
    Crop,
}

/// What a press with text under it, or the text tool, is doing.
pub(super) enum TextDrag {
    /// A press on the bare picture. A click makes a block that grows with what
    /// is typed; a drag fixes its width, or leads a callout's pointer to where
    /// its block goes. Both points are on screen.
    Create { press: Point, now: Point },
    /// Selecting letters in the open block.
    Select,
    Move {
        index: usize,
        press: Point,
        last: Point,
        moved: bool,
        /// The text tool opens a block that was clicked, not dragged.
        edit_on_click: bool,
    },
    Handle {
        handle: TextHandle,
        index: usize,
        origin: Box<AnnotationAction>,
        press: Point,
    },
}

/// The handle of the block under `view`, nearest first: on a small block they
/// crowd each other.
pub(super) fn text_handle_at(
    editor: &EditorState,
    t: ViewTransform,
    view: Point,
) -> Option<(usize, TextHandle)> {
    let index = editor.text_target()?;
    let block = editor.text_block(index)?;
    text_handles(&block)
        .into_iter()
        .map(|(handle, at)| {
            let at = t.image_to_view(at);
            ((view.x - at.x).hypot(view.y - at.y), handle)
        })
        .filter(|(distance, _)| *distance <= TEXT_HANDLE_REACH)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, handle)| (index, handle))
}

/// The selected marker whose pointer handle is under `view`.
pub(super) fn number_tail_at(editor: &EditorState, t: ViewTransform, view: Point) -> Option<usize> {
    let (index, tip) = editor.number_tail_handle()?;
    let tip = t.image_to_view(tip);
    ((view.x - tip.x).hypot(view.y - tip.y) <= TEXT_HANDLE_REACH).then_some(index)
}

/// A marker dragged far enough from the press points back at it.
pub(super) fn dragged_pointer(press: (f64, f64), now: (f64, f64)) -> bool {
    (now.0 - press.0).hypot(now.1 - press.1) >= TEXT_DRAG_LENGTH
}

/// The text block a press at `at` reaches. The text tool looks past other
/// objects for one; Select takes only what is on top.
pub(super) fn text_at(editor: &EditorState, at: Point) -> Option<usize> {
    let text_only = editor.selected_tool == Tool::Text;
    editor
        .actions
        .iter()
        .rposition(|action| {
            (!text_only || matches!(action, AnnotationAction::Text { .. }))
                && action_contains_point_with_padding(action, at, 0.0)
        })
        .filter(|index| matches!(editor.actions[*index], AnnotationAction::Text { .. }))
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
    if let Some(AnnotationAction::Text { font, shape, .. }) = editor.selected_action() {
        let (style, alignment, kind) = (font.style, font.alignment, shape.kind());
        editor.text_style = style;
        editor.text_alignment = alignment;
        editor.text_shape = kind;
    }
    if let Some(AnnotationAction::Obfuscate { method, amount, .. }) = editor.selected_action() {
        let (method, amount) = (*method, *amount);
        editor.obfuscate_method = method;
        editor.set_current_obfuscate_amount(amount);
    }
}

pub(super) fn commit_text(editor: &mut EditorState) {
    editor.finish_text_session();
}

impl RuneImageEditorState {
    fn view_point(x: f32, y: f32) -> Point {
        Point {
            x: f64::from(x),
            y: f64::from(y),
        }
    }

    /// A press that belongs to text: its handles, the open block, another
    /// block, or a new one. False leaves the press to the armed tool.
    fn press_text(&mut self, t: ViewTransform, view: Point, clicks: u32, shift: bool) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        let tool = editor.selected_tool;
        let at = t.view_to_image(view);
        if let Some((index, handle)) = text_handle_at(editor, t, view) {
            let origin = Box::new(editor.actions[index].clone());
            if editor.text_session().is_none() {
                editor.begin_history_interaction();
            }
            self.start_text_drag(TextDrag::Handle {
                handle,
                index,
                origin,
                press: at,
            });
            return true;
        }
        let open = editor.text_session().map(|session| session.index());
        if let Some(index) = open {
            let Some(block) = editor.text_block(index) else {
                return false;
            };
            let slack = 3.0 / t.scale.max(0.01);
            if block.content().grow(slack, slack).contains(at) {
                editor.press_text(at, clicks, shift);
                self.start_text_drag(TextDrag::Select);
                return true;
            }
            // The rim of the open block drags it.
            if block.contains(at, slack * 2.0) {
                self.start_text_drag(TextDrag::Move {
                    index,
                    press: view,
                    last: at,
                    moved: false,
                    edit_on_click: false,
                });
                return true;
            }
            editor.finish_text_session();
            self.refresh_preview();
        }
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if let Some(index) = text_at(editor, at) {
            editor.selected_action_index = Some(index);
            adopt_selection_style(editor);
            if clicks >= 2 {
                editor.edit_text(index, Some(at));
                self.start_text_drag(TextDrag::Select);
            } else {
                editor.begin_history_interaction();
                self.start_text_drag(TextDrag::Move {
                    index,
                    press: view,
                    last: at,
                    moved: false,
                    edit_on_click: tool == Tool::Text,
                });
            }
            return true;
        }
        if tool != Tool::Text {
            return false;
        }
        // The press that closes a block does nothing else.
        if open.is_some() {
            return true;
        }
        editor.clear_selection();
        if t.contains_view(view) {
            self.start_text_drag(TextDrag::Create {
                press: view,
                now: view,
            });
        }
        true
    }

    fn start_text_drag(&mut self, drag: TextDrag) {
        self.text_drag = Some(drag);
        self.gesture = Gesture::Text;
    }

    fn drag_text(&mut self, t: ViewTransform, view: Point) {
        let (Some(editor), Some(drag)) = (&mut self.editor, &mut self.text_drag) else {
            return;
        };
        let at = t.view_to_image(view);
        match drag {
            TextDrag::Create { now, .. } => *now = view,
            TextDrag::Select => editor.drag_text_selection(at),
            TextDrag::Move {
                index,
                press,
                last,
                moved,
                ..
            } => {
                *moved |= (view.x - press.x).hypot(view.y - press.y) >= TEXT_CLICK_SLOP;
                if *moved {
                    editor.move_text(*index, at.x - last.x, at.y - last.y);
                    *last = at;
                }
            }
            TextDrag::Handle {
                handle,
                index,
                origin,
                press,
            } => {
                let (dx, dy) = (at.x - press.x, at.y - press.y);
                match handle {
                    TextHandle::Left => editor.resize_text_width(*index, origin, true, dx),
                    TextHandle::Right => editor.resize_text_width(*index, origin, false, dx),
                    TextHandle::Scale => editor.scale_text(*index, origin, dx, dy),
                    TextHandle::Tail => editor.point_text_tail(*index, at),
                }
            }
        }
    }

    fn release_text(&mut self, t: ViewTransform, view: Point, cancelled: bool) {
        let (Some(editor), Some(drag)) = (&mut self.editor, self.text_drag.take()) else {
            return;
        };
        match drag {
            TextDrag::Create { press, .. } => {
                if cancelled {
                    return;
                }
                let (from, to) = (
                    t.view_to_image_clamped(press),
                    t.view_to_image_clamped(view),
                );
                let (across, travelled) = (
                    (view.x - press.x).abs(),
                    (view.x - press.x).hypot(view.y - press.y),
                );
                if editor.text_shape == TextShapeKind::Callout && travelled >= TEXT_DRAG_LENGTH {
                    editor.begin_new_text(to, None, Some(from));
                } else if across >= TEXT_DRAG_LENGTH {
                    let corner = Point {
                        x: from.x.min(to.x),
                        y: from.y,
                    };
                    editor.begin_new_text(corner, Some((to.x - from.x).abs()), None);
                } else {
                    editor.begin_new_text(from, None, None);
                }
            }
            TextDrag::Select => {}
            TextDrag::Move {
                index,
                moved,
                edit_on_click,
                last,
                ..
            } => {
                editor.finish_history_interaction();
                if !moved && edit_on_click && !cancelled {
                    editor.edit_text(index, Some(last));
                }
            }
            TextDrag::Handle { .. } => editor.finish_history_interaction(),
        }
    }

    pub(super) fn pointer_down(&mut self, x: f32, y: f32, clicks: u32, shift: bool) {
        if self.sample_fill_color(x, y) {
            return;
        }
        self.close_menu();
        self.gesture = Gesture::None;
        self.text_drag = None;
        let Some(t) = self.view_transform() else {
            return;
        };
        let view = Self::view_point(x, y);
        let takes_text = self
            .editor
            .as_ref()
            .is_some_and(|editor| matches!(editor.selected_tool, Tool::Text | Tool::Select));
        if takes_text && self.press_text(t, view, clicks, shift) {
            self.refresh_cursor();
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let at = t.view_to_image_clamped(view);

        let tool = editor.selected_tool;
        if matches!(tool, Tool::Select | Tool::Number) {
            if let Some(index) = number_tail_at(editor, t, view) {
                editor.begin_history_interaction();
                self.gesture = Gesture::NumberTail(index);
                return;
            }
        }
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
                adopt_selection_style(editor);
                if editor.begin_select_drag_with_scale(at, t.scale) {
                    self.gesture = Gesture::Move;
                }
            }
            // Taken by `press_text`.
            Tool::Text => {}
            Tool::Number => {
                if !editor.select_number_action_at_point_with_scale(at, t.scale) {
                    self.gesture = Gesture::Number {
                        press: (view.x, view.y),
                        now: (view.x, view.y),
                    };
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
            Gesture::Text => {
                self.drag_text(t, view);
                if posed {
                    self.request_preview();
                }
                return;
            }
            Gesture::Number { press, .. } => {
                self.gesture = Gesture::Number {
                    press,
                    now: (view.x, view.y),
                };
            }
            Gesture::NumberTail(index) => {
                editor.point_number_tail(index, t.view_to_image(view));
                recompose = posed;
            }
            Gesture::Draw { .. } => {
                editor.drag_shift_active = shift;
                editor.update_drag(t.view_to_image(view));
                // The stroke being drawn is part of the posed card.
                if posed {
                    let draft = editor.draft_action();
                    self.render_preview(draft);
                    return;
                }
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
            Gesture::Text => self.release_text(t, Self::view_point(x, y), cancelled),
            Gesture::Number { press, .. } => {
                if !cancelled {
                    let from = t.view_to_image_clamped(Point {
                        x: press.0,
                        y: press.1,
                    });
                    if dragged_pointer(press, (f64::from(x), f64::from(y))) {
                        let to = t.view_to_image_clamped(Self::view_point(x, y));
                        editor.place_number_marker(to, Some(from));
                    } else {
                        editor.place_number_marker(from, None);
                    }
                }
            }
            Gesture::NumberTail(_) => editor.finish_history_interaction(),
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
            .is_some_and(|editor| editor.text_session().is_some())
    }

    pub(super) fn commit_text_edit(&mut self) {
        if let Some(editor) = &mut self.editor {
            commit_text(editor);
        }
        self.refresh_preview();
    }

    /// Closes an open block before the picture leaves the editor, so one with
    /// nothing typed into it is not drawn.
    pub(super) fn finish_typing(&mut self) {
        if self.text_edit_active() {
            self.commit_text_edit();
        }
    }

    /// Opens the selected block for typing, as Enter does.
    pub(super) fn edit_selected_text(&mut self) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if !matches!(editor.selected_tool, Tool::Text | Tool::Select) {
            return false;
        }
        editor
            .selected_action_index
            .is_some_and(|index| editor.edit_text(index, None))
    }

    /// Ctrl+V or Shift+Insert into the open text block.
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
        editor.insert_text(text);
        if self.pose_active() {
            self.request_preview();
        }
    }

    /// What an input method composes or commits, for the open block.
    pub(super) fn composed_input(&mut self, ime: &Ime) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor.text_session().is_none() {
            return false;
        }
        match ime {
            Ime::Preedit(text, cursor, ..) => editor.set_text_preedit(text, *cursor),
            Ime::Commit(text) => {
                editor.commit_composed_text(text);
            }
            _ => return false,
        }
        true
    }

    /// Where the open block's caret is on the canvas, as a key, position and
    /// height. The input method follows it, and puts its candidates there.
    pub(super) fn text_caret_on_screen(&self) -> Option<(String, f32, f32, f32)> {
        if self.motion.active()
            || self.modals.is_open()
            || self.upscale.is_some()
            || self.busy_exporting()
        {
            return None;
        }
        let editor = self.editor.as_ref()?;
        let session = editor.text_session()?;
        let t = self.view_transform()?;
        let (block, caret) = match editor.composing_text() {
            Some(composing) => (TextBlock::of(&composing.action)?, composing.caret),
            None => (editor.text_block(session.index())?, session.caret()),
        };
        let (x, top, height) = block.caret(caret);
        let at = t.image_to_view(Point { x, y: top });
        // Naming the caret after its session drops a composition left behind.
        let (serial, composition) = session.input_target();
        Some((
            format!("text-caret-{serial}-{composition}"),
            at.x as f32,
            at.y as f32,
            (height * t.scale) as f32,
        ))
    }

    /// Typing into the open text block. Returns false for keys it leaves alone.
    pub(super) fn text_key(&mut self, key: &Key, mods: Mods) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor.text_session().is_none() {
            return false;
        }
        let word = mods.cmd || mods.ctrl;
        let go = |editor: &mut EditorState, plain: CaretMove, by: CaretMove| {
            editor.move_text_caret(if word { by } else { plain }, mods.shift);
        };
        match key {
            // Escape keeps what was typed; undo takes it back.
            Key::Escape => {
                editor.finish_text_session();
            }
            Key::Enter if word => {
                editor.finish_text_session();
            }
            Key::Enter => {
                editor.insert_text("\n");
            }
            Key::Backspace => {
                editor.erase_text(false, word);
            }
            Key::Delete => {
                editor.erase_text(true, word);
            }
            Key::Left => go(editor, CaretMove::Left, CaretMove::WordLeft),
            Key::Right => go(editor, CaretMove::Right, CaretMove::WordRight),
            Key::Up => go(editor, CaretMove::Up, CaretMove::Up),
            Key::Down => go(editor, CaretMove::Down, CaretMove::Down),
            Key::Home => go(editor, CaretMove::LineStart, CaretMove::Start),
            Key::End => go(editor, CaretMove::LineEnd, CaretMove::End),
            Key::Command('a') => editor.select_all_text(),
            Key::Command('c') => self.clipboard_out = editor.selected_text(),
            Key::Command('x') => {
                self.clipboard_out = editor.selected_text();
                if self.clipboard_out.is_some() {
                    editor.erase_text(false, false);
                }
            }
            Key::Command(c @ ('z' | 'y')) => {
                let redo = *c == 'y' || mods.shift;
                if !editor.undo_typing(redo) {
                    // Nothing typed is left, so the document's undo takes over.
                    editor.finish_text_session();
                    return false;
                }
            }
            Key::Command('b') => {
                editor.toggle_text_bold();
            }
            Key::Command('i') => {
                editor.toggle_text_italic();
            }
            // Ctrl+Alt is AltGr on Windows and types a character.
            Key::Text(text) if !mods.cmd || mods.alt => {
                editor.insert_text(text);
            }
            _ => return false,
        }
        true
    }

    /// Whether a style toggle in the toolbar shows as on.
    pub(super) fn text_style_is(&self, bold: bool) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            matches!(
                (editor.text_style, bold),
                (FontStyle::Bold | FontStyle::BoldItalic, true)
                    | (FontStyle::Italic | FontStyle::BoldItalic, false)
            )
        })
    }
}
