//! Typing into a text block on the canvas. The block being edited is the
//! annotation itself, so what is typed is drawn exactly as it will be saved.
//! One session is one undo step of the document; typing has its own undo while
//! the session is open.

use unicode_segmentation::UnicodeSegmentation;

use super::super::render::{text_padding, BoxF, TextBlock};
use super::super::selection::translate_action;
use super::super::types::{
    AnnotationAction, DrawColor, FontSettings, FontStyle, Point, TextAlignment, TextDecoration,
    TextShape, TextShapeKind,
};
use super::history::{DocumentSnapshot, HistoryKind};
use super::EditorState;

/// Typing undo steps kept for one session.
const UNDO_STEPS: usize = 200;
/// The corner handle's range, in the toolbar's text size units.
const MIN_SCALED_SIZE: f64 = 8.0;
const MAX_SCALED_SIZE: f64 = 300.0;

#[derive(Clone)]
struct Typed {
    text: String,
    caret: usize,
    anchor: usize,
}

/// Keystrokes of one kind in a row undo together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stroke {
    Type,
    Erase,
    Other,
}

struct Preedit {
    text: String,
    /// Where the input method's own caret is in it, in bytes.
    cursor: Option<(usize, usize)>,
}

/// The open block with what is being composed set into it.
pub struct Composing {
    pub action: AnnotationAction,
    /// The composed bytes, to underline.
    pub range: (usize, usize),
    pub caret: usize,
}

pub struct TextSession {
    index: usize,
    /// Byte offsets into the block's text.
    caret: usize,
    anchor: usize,
    /// The column Up and Down keep to.
    column: Option<f64>,
    pub caret_visible: bool,
    before: DocumentSnapshot,
    /// This session made the block, so leaving it empty leaves no trace.
    created: bool,
    /// Where a new callout's tip sits under its block, until it is dragged.
    tip_offset: Option<(f64, f64)>,
    /// What an input method is still composing: shown at the caret, not yet in
    /// the text.
    preedit: Option<Preedit>,
    /// With [`Self::composition`], names the caret the input method writes to.
    serial: u64,
    composition: u32,
    undo: Vec<Typed>,
    redo: Vec<Typed>,
    last: Option<Stroke>,
}

impl TextSession {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Changes whenever a composition must not carry on: another block, or a
    /// caret that moved while composing.
    pub fn input_target(&self) -> (u64, u32) {
        (self.serial, self.composition)
    }

    /// The selected bytes, empty when there is only a caret.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
}

/// Where a new pointer reaches: just under the block, leaning left.
fn default_tip(frame: BoxF, size: f64) -> Point {
    Point {
        x: frame.x + size * 0.25,
        y: frame.bottom() + size * 0.85,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretMove {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    Start,
    End,
}

/// Where Backspace reaches from `index`.
fn erase_back_to(text: &str, index: usize) -> usize {
    let start = previous_grapheme(text, index);
    let cluster = &text[start..index];
    let emoji = cluster.chars().any(|c| {
        matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{20e3}' | '\u{1f1e6}'..='\u{1f1ff}'
            | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}')
    });
    match cluster.chars().next_back() {
        Some(last) if !emoji && cluster != "\r\n" => index - last.len_utf8(),
        _ => start,
    }
}

fn previous_grapheme(text: &str, index: usize) -> usize {
    text[..index]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(at, _)| at)
}

fn next_grapheme(text: &str, index: usize) -> usize {
    text[index..]
        .graphemes(true)
        .next()
        .map_or(text.len(), |g| index + g.len())
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

fn previous_word(text: &str, index: usize) -> usize {
    text[..index]
        .split_word_bound_indices()
        .rev()
        .find(|(_, segment)| is_word(segment))
        .map_or(0, |(at, _)| at)
}

fn next_word(text: &str, index: usize) -> usize {
    text[index..]
        .split_word_bound_indices()
        .find(|(_, segment)| is_word(segment))
        .map_or(text.len(), |(at, segment)| index + at + segment.len())
}

/// The word, or the run of spaces or signs, around `index`.
fn word_at(text: &str, index: usize) -> (usize, usize) {
    let mut found = (0, 0);
    for (at, segment) in text.split_word_bound_indices() {
        found = (at, at + segment.len());
        if index < found.1 {
            break;
        }
    }
    found
}

impl EditorState {
    pub fn text_session(&self) -> Option<&TextSession> {
        self.text_session.as_ref()
    }

    pub fn text_block(&self, index: usize) -> Option<TextBlock> {
        TextBlock::of(self.actions.get(index)?)
    }

    /// The text of the block being edited.
    pub fn editing_text(&self) -> Option<&str> {
        match self.actions.get(self.text_session.as_ref()?.index)? {
            AnnotationAction::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    fn new_text_font(&self) -> FontSettings {
        FontSettings {
            family: self.text_font_family.clone(),
            size: self.text_pixel_size(),
            style: self.text_style,
            decoration: TextDecoration::None,
            alignment: self.text_alignment,
        }
    }

    /// Where a callout points until it is dragged somewhere: below the block.
    fn default_tail(position: Point, font: &FontSettings, wrap: Option<f64>) -> Point {
        let frame = TextBlock::new(
            position,
            "",
            font,
            wrap.or(Some(font.size * 5.0)),
            TextShape::Label,
        )
        .frame();
        default_tip(frame, font.size)
    }

    fn shape_of(&self, kind: TextShapeKind, tail: Point) -> TextShape {
        match kind {
            TextShapeKind::Plain => TextShape::Plain,
            TextShapeKind::Outline => TextShape::Outline,
            TextShapeKind::Label => TextShape::Label,
            TextShapeKind::Callout => TextShape::Callout { tail },
        }
    }

    /// Starts a new block whose first line is centred on `at`. `wrap` fixes its
    /// width; without one it grows with what is typed. `tail` is where a
    /// callout points.
    pub fn begin_new_text(&mut self, at: Point, wrap: Option<f64>, tail: Option<Point>) {
        self.finish_text_session();
        let font = self.new_text_font();
        let size = font.size;
        let (min_x, min_y, max_x, max_y) = self.annotation_canvas_bounds();
        let kind = self.text_shape;
        let pad = text_padding(self.shape_of(kind, at), size).0;
        let position = Point {
            x: at.x.min(max_x - size * 2.0 - pad).max(min_x + pad),
            y: (at.y + size * 0.36)
                .min(max_y - size * 0.4)
                .max(min_y + size),
        };
        let wrap = wrap.map(|wrap| wrap.min(max_x - position.x - pad).max(size));
        let follows = tail.is_none() && kind == TextShapeKind::Callout;
        let tail = tail.unwrap_or_else(|| Self::default_tail(position, &font, wrap));
        let before = self.document_snapshot();
        self.actions.push(AnnotationAction::Text {
            position,
            text: String::new(),
            color: self.selected_color,
            font,
            max_width: wrap,
            shadow: self.draw_object_shadow,
            background_color: None,
            shape: self.shape_of(kind, tail),
        });
        let index = self.actions.len() - 1;
        self.open_session(index, 0, before, true);
        if follows {
            let frame = self.text_block(index).map(|block| block.frame());
            if let (Some(session), Some(frame)) = (&mut self.text_session, frame) {
                session.tip_offset = Some((tail.x - frame.x, tail.y - frame.bottom()));
            }
        }
        self.keep_text_on_canvas();
    }

    /// Opens an existing block, with the caret where `at` was pressed.
    pub fn edit_text(&mut self, index: usize, at: Option<Point>) -> bool {
        if self
            .text_session
            .as_ref()
            .is_some_and(|session| session.index == index)
        {
            return true;
        }
        self.finish_text_session();
        let Some(block) = self.text_block(index) else {
            return false;
        };
        let Some(AnnotationAction::Text { text, .. }) = self.actions.get(index) else {
            return false;
        };
        let caret = at.map_or(text.len(), |at| block.index_at(at));
        let before = self.document_snapshot();
        self.open_session(index, caret, before, false);
        true
    }

    fn open_session(
        &mut self,
        index: usize,
        caret: usize,
        before: DocumentSnapshot,
        created: bool,
    ) {
        self.selected_action_index = Some(index);
        self.select_drag_anchor = None;
        self.select_resize_handle = None;
        self.history_interaction_before = None;
        self.text_input_session_id = self.text_input_session_id.wrapping_add(1);
        self.text_session = Some(TextSession {
            serial: self.text_input_session_id,
            composition: 0,
            preedit: None,
            index,
            caret,
            anchor: caret,
            column: None,
            caret_visible: true,
            before,
            created,
            tip_offset: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
        });
    }

    /// Shows what an input method is composing; empty ends the composition.
    pub fn set_text_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        if let Some(session) = &mut self.text_session {
            session.preedit = (!text.is_empty()).then(|| Preedit {
                text: text.to_string(),
                cursor,
            });
            session.caret_visible = true;
        }
    }

    /// Takes what an input method committed in place of what it was composing.
    pub fn commit_composed_text(&mut self, text: &str) -> bool {
        if let Some(session) = &mut self.text_session {
            session.preedit = None;
        }
        self.insert_text(text)
    }

    /// Keeps a composition the user walked away from, as typed, and stops the
    /// input method writing it again somewhere else.
    pub fn end_composition(&mut self) {
        let Some(preedit) = self
            .text_session
            .as_mut()
            .and_then(|session| session.preedit.take())
        else {
            return;
        };
        if let Some(session) = &mut self.text_session {
            session.composition = session.composition.wrapping_add(1);
        }
        self.insert_text(&preedit.text);
    }

    /// The open block as it reads mid-composition, or `None` between them.
    pub fn composing_text(&self) -> Option<Composing> {
        let session = self.text_session.as_ref()?;
        let preedit = session.preedit.as_ref()?;
        let mut action = self.actions.get(session.index)?.clone();
        let AnnotationAction::Text { text, .. } = &mut action else {
            return None;
        };
        let (from, to) = session.selection();
        text.replace_range(from..to, &preedit.text);
        let within = preedit
            .cursor
            .map_or(preedit.text.len(), |(_, end)| end.min(preedit.text.len()));
        Some(Composing {
            action,
            range: (from, from + preedit.text.len()),
            caret: from + within,
        })
    }

    /// Closes the open block. One left without letters is removed.
    pub fn finish_text_session(&mut self) -> bool {
        self.end_composition();
        let Some(session) = self.text_session.take() else {
            return false;
        };
        if session.index >= self.actions.len() {
            return false;
        }
        let mut action = self.actions.remove(session.index);
        let AnnotationAction::Text { text, .. } = &mut action else {
            self.actions.insert(session.index, action);
            return false;
        };
        text.truncate(text.trim_end().len());
        if text.is_empty() {
            self.selected_action_index = None;
            if !session.created {
                self.commit_history_change(session.before, HistoryKind::Edit);
            }
            return true;
        }
        self.expand_canvas_for_action_if_needed(&mut action);
        self.actions.insert(session.index, action);
        self.selected_action_index = Some(session.index);
        self.commit_history_change(session.before, HistoryKind::Edit);
        true
    }

    /// Takes the open block back to how the session found it.
    pub fn discard_text_session(&mut self) -> bool {
        let Some(session) = self.text_session.take() else {
            return false;
        };
        if session.index >= self.actions.len() {
            return false;
        }
        if session.created {
            self.actions.remove(session.index);
        } else {
            // Removing a block that was already there is its own undo step.
            let before = session.before;
            self.actions.remove(session.index);
            self.commit_history_change(before, HistoryKind::Edit);
        }
        self.selected_action_index = None;
        true
    }

    pub fn blink_text_caret(&mut self) {
        if let Some(session) = &mut self.text_session {
            session.caret_visible = !session.caret_visible;
        }
    }

    /// Replaces the bytes `from..to` with `with`, as one keystroke of `kind`.
    fn edit_range(&mut self, from: usize, to: usize, with: &str, kind: Stroke) -> bool {
        let Some(session) = &mut self.text_session else {
            return false;
        };
        let Some(AnnotationAction::Text { text, .. }) = self.actions.get_mut(session.index) else {
            return false;
        };
        if from == to && with.is_empty() {
            return false;
        }
        // A space ends a word, so the next word is its own step.
        let joins = session.last == Some(kind)
            && kind != Stroke::Other
            && session.caret == session.anchor
            && !with.starts_with(char::is_whitespace);
        if !joins {
            session.undo.push(Typed {
                text: text.clone(),
                caret: session.caret,
                anchor: session.anchor,
            });
            if session.undo.len() > UNDO_STEPS {
                session.undo.remove(0);
            }
        }
        session.redo.clear();
        session.last = Some(kind);
        text.replace_range(from..to, with);
        session.caret = from + with.len();
        session.anchor = session.caret;
        session.column = None;
        session.caret_visible = true;
        self.clear_redo_history();
        self.keep_text_on_canvas();
        true
    }

    /// Types or pastes at the caret, over any selection.
    pub fn insert_text(&mut self, new: &str) -> bool {
        self.end_composition();
        let clean: String = super::normalize_pasted_line_endings(new)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        if clean.is_empty() {
            return false;
        }
        let kind = if clean.chars().count() == 1 {
            Stroke::Type
        } else {
            Stroke::Other
        };
        let Some((from, to)) = self.text_session.as_ref().map(TextSession::selection) else {
            return false;
        };
        self.edit_range(from, to, &clean, kind)
    }

    /// Backspace (`forward` false) and Delete, by character or by word.
    pub fn erase_text(&mut self, forward: bool, word: bool) -> bool {
        self.end_composition();
        let Some(session) = &self.text_session else {
            return false;
        };
        let (from, to) = session.selection();
        if from < to {
            return self.edit_range(from, to, "", Stroke::Other);
        }
        let Some(text) = self.editing_text() else {
            return false;
        };
        let other = match (forward, word) {
            (false, false) => erase_back_to(text, from),
            (false, true) => previous_word(text, from),
            (true, false) => next_grapheme(text, from),
            (true, true) => next_word(text, from),
        };
        let kind = if word { Stroke::Other } else { Stroke::Erase };
        self.edit_range(from.min(other), from.max(other), "", kind)
    }

    pub fn move_text_caret(&mut self, movement: CaretMove, extend: bool) {
        self.end_composition();
        let Some(session) = &self.text_session else {
            return;
        };
        let index = session.index;
        let (caret, column) = (session.caret, session.column);
        let (from, to) = session.selection();
        let (Some(block), Some(AnnotationAction::Text { text, .. })) =
            (self.text_block(index), self.actions.get(index))
        else {
            return;
        };
        // Without Shift an arrow first collapses a selection to that side.
        let collapsing = !extend && from != to;
        let mut keep = None;
        let backward = block.right_to_left();
        let next = match movement {
            CaretMove::Left if collapsing => {
                if backward {
                    to
                } else {
                    from
                }
            }
            CaretMove::Right if collapsing => {
                if backward {
                    from
                } else {
                    to
                }
            }
            CaretMove::Left => block.move_sideways(caret, false),
            CaretMove::Right => block.move_sideways(caret, true),
            CaretMove::WordLeft if backward => next_word(text, caret),
            CaretMove::WordRight if backward => previous_word(text, caret),
            CaretMove::WordLeft => previous_word(text, caret),
            CaretMove::WordRight => next_word(text, caret),
            CaretMove::Up | CaretMove::Down => {
                let (next, x) = block.move_vertical(caret, column, movement == CaretMove::Down);
                keep = Some(x);
                next
            }
            CaretMove::LineStart => block.line_bounds(caret).0,
            CaretMove::LineEnd => block.line_bounds(caret).1,
            CaretMove::Start => 0,
            CaretMove::End => text.len(),
        };
        self.set_text_caret(next, extend);
        if let Some(session) = &mut self.text_session {
            session.column = keep;
        }
    }

    fn set_text_caret(&mut self, caret: usize, extend: bool) {
        if let Some(session) = &mut self.text_session {
            session.caret = caret;
            if !extend {
                session.anchor = caret;
            }
            session.column = None;
            session.caret_visible = true;
            session.last = None;
        }
    }

    /// A press in the open block: one places the caret, two take a word,
    /// three everything.
    pub fn press_text(&mut self, at: Point, clicks: u32, extend: bool) {
        self.end_composition();
        let Some(index) = self.text_session.as_ref().map(TextSession::index) else {
            return;
        };
        let Some(block) = self.text_block(index) else {
            return;
        };
        let hit = block.index_at(at);
        match clicks {
            0 | 1 => self.set_text_caret(hit, extend),
            2 => {
                let (from, to) = word_at(self.editing_text().unwrap_or_default(), hit);
                self.set_text_caret(from, false);
                self.set_text_caret(to, true);
            }
            _ => self.select_all_text(),
        }
    }

    /// Extends the selection to the pointer.
    pub fn drag_text_selection(&mut self, at: Point) {
        let Some(index) = self.text_session.as_ref().map(TextSession::index) else {
            return;
        };
        if let Some(block) = self.text_block(index) {
            self.set_text_caret(block.index_at(at), true);
        }
    }

    pub fn select_all_text(&mut self) {
        self.end_composition();
        let end = self.editing_text().map_or(0, str::len);
        self.set_text_caret(0, false);
        self.set_text_caret(end, true);
    }

    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.text_session.as_ref()?.selection();
        (from < to).then(|| self.editing_text().map(|text| text[from..to].to_string()))?
    }

    /// Steps back through what was typed. False when there is nothing left, so
    /// the document's own undo can take over.
    pub fn undo_typing(&mut self, redo: bool) -> bool {
        self.end_composition();
        let Some(session) = &mut self.text_session else {
            return false;
        };
        let Some(AnnotationAction::Text { text, .. }) = self.actions.get_mut(session.index) else {
            return false;
        };
        let (from, to) = if redo {
            (&mut session.redo, &mut session.undo)
        } else {
            (&mut session.undo, &mut session.redo)
        };
        let Some(step) = from.pop() else {
            return false;
        };
        to.push(Typed {
            text: std::mem::replace(text, step.text),
            caret: session.caret,
            anchor: session.anchor,
        });
        session.caret = step.caret;
        session.anchor = step.anchor;
        session.column = None;
        session.caret_visible = true;
        session.last = None;
        true
    }

    /// An auto-width block that reaches the right edge starts wrapping there,
    /// and one that reaches the bottom moves up.
    fn keep_text_on_canvas(&mut self) {
        let Some(index) = self.text_session.as_ref().map(TextSession::index) else {
            return;
        };
        let (_, min_y, max_x, max_y) = self.annotation_canvas_bounds();
        let Some(block) = self.text_block(index) else {
            return;
        };
        let pad = block.frame().right() - block.content().right();
        if let Some(AnnotationAction::Text {
            position,
            font,
            max_width,
            ..
        }) = self.actions.get_mut(index)
        {
            if max_width.is_none() && block.frame().right() > max_x {
                *max_width = Some((max_x - position.x - pad).max(font.size * 3.0));
            }
        }
        let offset = self
            .text_session
            .as_ref()
            .and_then(|session| session.tip_offset);
        self.settle_tip(index, offset);
        let Some(bounds) = self.text_block(index).map(|block| block.bounds()) else {
            return;
        };
        let lift = (bounds.bottom() - max_y).min(bounds.y - min_y);
        if lift > 0.0 {
            if let Some(AnnotationAction::Text { position, .. }) = self.actions.get_mut(index) {
                position.y -= lift;
            }
            self.settle_tip(index, offset);
        }
    }

    fn settle_tip(&mut self, index: usize, offset: Option<(f64, f64)>) {
        let (Some((dx, dy)), Some(frame)) =
            (offset, self.text_block(index).map(|block| block.frame()))
        else {
            return;
        };
        if let Some(AnnotationAction::Text {
            shape: TextShape::Callout { tail },
            ..
        }) = self.actions.get_mut(index)
        {
            *tail = Point {
                x: frame.x + dx,
                y: frame.bottom() + dy,
            };
        }
    }

    /// Moves a block, keeping it and its tip on the canvas.
    pub fn move_text(&mut self, index: usize, dx: f64, dy: f64) {
        let (min_x, min_y, max_x, max_y) = self.annotation_canvas_bounds();
        let Some(bounds) = self.text_block(index).map(|block| block.bounds()) else {
            return;
        };
        // A block already past an edge may only come back.
        let dx = dx.clamp(
            (min_x - bounds.x).min(0.0),
            (max_x - bounds.right()).max(0.0),
        );
        let dy = dy.clamp(
            (min_y - bounds.y).min(0.0),
            (max_y - bounds.bottom()).max(0.0),
        );
        if let Some(action) = self.actions.get_mut(index) {
            if translate_action(action, dx, dy) {
                self.clear_redo_history();
            }
        }
    }

    /// Drags a side handle by `dx` from where `origin` had it.
    pub fn resize_text_width(
        &mut self,
        index: usize,
        origin: &AnnotationAction,
        left: bool,
        dx: f64,
    ) {
        let (min_x, _, max_x, _) = self.annotation_canvas_bounds();
        let Some(block) = TextBlock::of(origin) else {
            return;
        };
        let (content, frame) = (block.content(), block.frame());
        let pad = content.x - frame.x;
        let room = if left {
            content.right() - min_x - pad
        } else {
            max_x - content.x - pad
        };
        let mut next = origin.clone();
        let AnnotationAction::Text {
            position,
            font,
            max_width,
            ..
        } = &mut next
        else {
            return;
        };
        let least = font.size * 2.0;
        let width = (content.w + if left { -dx } else { dx }).clamp(least, room.max(least));
        if left {
            position.x += content.w - width;
        }
        *max_width = Some(width);
        self.replace_text(index, next);
    }

    /// Drags the corner handle by `dx`, `dy`: the block grows from its top left.
    pub fn scale_text(&mut self, index: usize, origin: &AnnotationAction, dx: f64, dy: f64) {
        let Some(frame) = TextBlock::of(origin).map(|block| block.frame()) else {
            return;
        };
        let scale = self.annotation_scale();
        let mut next = origin.clone();
        let AnnotationAction::Text {
            position,
            font,
            max_width,
            ..
        } = &mut next
        else {
            return;
        };
        // How far the pointer went along the diagonal.
        let along = ((frame.w + dx) * frame.w + (frame.h + dy) * frame.h)
            / (frame.w * frame.w + frame.h * frame.h).max(1.0);
        let size = (font.size * along).clamp(MIN_SCALED_SIZE * scale, MAX_SCALED_SIZE * scale);
        let factor = size / font.size;
        position.x = frame.x + (position.x - frame.x) * factor;
        position.y = frame.y + (position.y - frame.y) * factor;
        font.size = size;
        *max_width = max_width.map(|width| width * factor);
        self.text_size = size / scale;
        self.replace_text(index, next);
    }

    /// Points a callout at `tip`. A label given a pointer becomes a callout.
    pub fn point_text_tail(&mut self, index: usize, tip: Point) {
        let (min_x, min_y, max_x, max_y) = self.annotation_canvas_bounds();
        let Some(mut next) = self.actions.get(index).cloned() else {
            return;
        };
        if let AnnotationAction::Text { shape, .. } = &mut next {
            if matches!(shape, TextShape::Label | TextShape::Callout { .. }) {
                *shape = TextShape::Callout {
                    tail: Point {
                        x: tip.x.clamp(min_x, max_x),
                        y: tip.y.clamp(min_y, max_y),
                    },
                };
                if let Some(session) = &mut self.text_session {
                    session.tip_offset = None;
                }
                self.replace_text(index, next);
            }
        }
    }

    fn replace_text(&mut self, index: usize, next: AnnotationAction) {
        if let Some(action) = self.actions.get_mut(index) {
            if *action != next {
                *action = next;
                self.clear_redo_history();
            }
        }
    }

    /// The text block the toolbar and the handles act on: the open one or the
    /// selected one.
    pub fn text_target(&self) -> Option<usize> {
        self.text_session
            .as_ref()
            .map(TextSession::index)
            .or(self.selected_action_index)
            .filter(|index| {
                matches!(
                    self.actions.get(*index),
                    Some(AnnotationAction::Text { .. })
                )
            })
    }

    /// Applies a change of look to the block the toolbar acts on. Inside a
    /// session the change belongs to the session's undo step.
    pub(super) fn restyle_text(
        &mut self,
        change: impl FnOnce(&mut FontSettings, &mut TextShape, &mut DrawColor),
    ) -> bool {
        let Some(index) = self.text_target() else {
            return false;
        };
        let in_session = self.text_session.is_some();
        let before = (!in_session).then(|| self.document_snapshot());
        let Some(AnnotationAction::Text {
            font, shape, color, ..
        }) = self.actions.get_mut(index)
        else {
            return false;
        };
        let was = (font.clone(), *shape, *color);
        change(font, shape, color);
        if (font.clone(), *shape, *color) == was {
            return false;
        }
        self.clear_redo_history();
        match before {
            Some(before) => self.commit_property_edit(before),
            None => self.keep_text_on_canvas(),
        }
        true
    }

    pub fn set_text_shape(&mut self, kind: TextShapeKind) -> bool {
        self.text_shape = kind;
        let Some(block) = self.text_target().and_then(|index| self.text_block(index)) else {
            return false;
        };
        let frame = block.frame();
        self.restyle_text(|font, shape, _| {
            if shape.kind() == kind {
                return;
            }
            let tail = default_tip(frame, font.size);
            *shape = match kind {
                TextShapeKind::Plain => TextShape::Plain,
                TextShapeKind::Outline => TextShape::Outline,
                TextShapeKind::Label => TextShape::Label,
                TextShapeKind::Callout => TextShape::Callout { tail },
            };
        })
    }

    pub fn toggle_text_bold(&mut self) -> bool {
        self.text_style = match self.text_style {
            FontStyle::Normal => FontStyle::Bold,
            FontStyle::Bold => FontStyle::Normal,
            FontStyle::Italic => FontStyle::BoldItalic,
            FontStyle::BoldItalic => FontStyle::Italic,
        };
        let style = self.text_style;
        self.restyle_text(|font, _, _| font.style = style)
    }

    pub fn toggle_text_italic(&mut self) -> bool {
        self.text_style = match self.text_style {
            FontStyle::Normal => FontStyle::Italic,
            FontStyle::Italic => FontStyle::Normal,
            FontStyle::Bold => FontStyle::BoldItalic,
            FontStyle::BoldItalic => FontStyle::Bold,
        };
        let style = self.text_style;
        self.restyle_text(|font, _, _| font.style = style)
    }

    pub fn cycle_text_alignment(&mut self) -> bool {
        self.text_alignment = match self.text_alignment {
            TextAlignment::Left => TextAlignment::Center,
            TextAlignment::Center => TextAlignment::Right,
            TextAlignment::Right => TextAlignment::Left,
        };
        let alignment = self.text_alignment;
        self.restyle_text(|font, _, _| font.alignment = alignment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    fn open(text: &str) -> EditorState {
        let mut state = EditorState::new(RgbaImage::new(600, 400));
        state.begin_new_text(Point { x: 60.0, y: 100.0 }, None, None);
        if !text.is_empty() {
            state.insert_text(text);
        }
        state
    }

    fn caret(state: &EditorState) -> usize {
        state.text_session().unwrap().caret()
    }

    #[test]
    fn a_composition_shows_at_the_caret_and_is_typed_once() {
        let mut state = open("Xin ");
        state.set_text_preedit("chà", Some((4, 4)));
        assert_eq!(
            state.editing_text(),
            Some("Xin "),
            "nothing is committed yet"
        );
        let composing = state.composing_text().unwrap();
        assert!(
            matches!(&composing.action, AnnotationAction::Text { text, .. } if text == "Xin chà")
        );
        assert_eq!((composing.range, composing.caret), ((4, 8), 8));

        state.commit_composed_text("chào");
        assert!(state.composing_text().is_none());
        assert_eq!(state.editing_text(), Some("Xin chào"));
    }

    #[test]
    fn walking_away_mid_composition_keeps_it_and_renames_the_caret() {
        let mut state = open("日本");
        let target = state.text_session().unwrap().input_target();
        state.set_text_preedit("ご", None);
        state.press_text(Point { x: 0.0, y: 100.0 }, 1, false);
        assert_eq!(state.editing_text(), Some("日本ご"));
        assert_ne!(state.text_session().unwrap().input_target(), target);

        state.set_text_preedit("한", None);
        state.finish_text_session();
        assert!(
            matches!(&state.actions[0], AnnotationAction::Text { text, .. } if text.contains('한'))
        );
    }

    #[test]
    fn backspace_takes_one_mark_but_a_whole_emoji() {
        // Thai ko kai with a tone mark, then a family made of three people.
        let mut state = open("\u{e01}\u{e49}");
        state.erase_text(false, false);
        assert_eq!(state.editing_text(), Some("\u{e01}"));
        state.insert_text("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}");
        state.erase_text(false, false);
        assert_eq!(state.editing_text(), Some("\u{e01}"));
        state.insert_text("\u{1f1fb}\u{1f1f3}");
        state.erase_text(false, false);
        assert_eq!(state.editing_text(), Some("\u{e01}"));
    }

    #[test]
    fn arrows_follow_the_screen_in_right_to_left_writing() {
        for text in [
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd}",
            "\u{645}\u{631}\u{62d}\u{628}\u{627}",
        ] {
            let mut state = open(text);
            assert_eq!(caret(&state), text.len());
            let block = state.text_block(0).unwrap();
            assert!(block.right_to_left());
            // The end of the word is on the left, so Right heads back into it.
            let at_end = block.caret(text.len()).0;
            state.move_text_caret(CaretMove::Right, false);
            assert!(caret(&state) < text.len());
            assert!(block.caret(caret(&state)).0 > at_end);
            state.move_text_caret(CaretMove::Left, false);
            assert_eq!(caret(&state), text.len());
        }
        let mut state = open("abc");
        state.move_text_caret(CaretMove::Left, false);
        assert_eq!(caret(&state), 2);
        state.move_text_caret(CaretMove::Right, false);
        assert_eq!(caret(&state), 3);
    }
}
