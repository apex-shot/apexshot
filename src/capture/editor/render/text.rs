//! Text annotations. One Pango layout per block decides how it is drawn, what
//! its selection box covers, where a press lands and where the caret stands, so
//! the screen, the export and the pointer always agree.

use pango::prelude::*;

use super::super::types::{
    AnnotationAction, DrawColor, FontSettings, FontStyle, MoveHandle, Point, TextAlignment,
    TextDecoration, TextEditBounds, TextShape,
};
use super::{
    MOVE_HANDLE_OUTLINE_WIDTH, MOVE_HANDLE_RADIUS, RESIZE_HANDLE_SIZE, TEXT_EDIT_BORDER_COLOR,
    TEXT_EDIT_BORDER_RADIUS, TEXT_EDIT_BORDER_WIDTH,
};

/// A rectangle in image pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl BoxF {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn grow(&self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x - dx,
            y: self.y - dy,
            w: self.w + dx * 2.0,
            h: self.h + dy * 2.0,
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    fn including(&self, p: Point) -> Self {
        let x = self.x.min(p.x);
        let y = self.y.min(p.y);
        Self {
            x,
            y,
            w: self.right().max(p.x) - x,
            h: self.bottom().max(p.y) - y,
        }
    }
}

struct Line {
    line: pango::LayoutLine,
    /// Byte range in the text, without the newline that ends a paragraph.
    start: usize,
    end: usize,
    x: f64,
    width: f64,
    baseline: f64,
}

/// A text annotation laid out in image pixels.
///
/// `position` is the baseline of the first line at the left edge of the block,
/// which is where text saved by earlier versions was drawn.
pub struct TextBlock {
    /// The lines point back into the layout, so it lives as long as they do.
    layout: pango::Layout,
    /// The text reads from the right, as Arabic and Hebrew do.
    right_to_left: bool,
    lines: Vec<Line>,
    text: String,
    content: BoxF,
    frame: BoxF,
    shape: TextShape,
    font: FontSettings,
    line_height: f64,
    underline: (f64, f64),
    strikethrough: (f64, f64),
}

fn line_height(size: f64) -> f64 {
    (size * 1.2).max(size + 4.0)
}

fn units(value: f64) -> i32 {
    (value * f64::from(pango::SCALE)).round() as i32
}

fn pixels(value: i32) -> f64 {
    f64::from(value) / f64::from(pango::SCALE)
}

fn description(font: &FontSettings) -> pango::FontDescription {
    let mut description = pango::FontDescription::new();
    description.set_family(&font.family);
    description.set_absolute_size(font.size.max(1.0) * f64::from(pango::SCALE));
    description.set_weight(match font.style {
        FontStyle::Bold | FontStyle::BoldItalic => pango::Weight::Bold,
        FontStyle::Normal | FontStyle::Italic => pango::Weight::Normal,
    });
    description.set_style(match font.style {
        FontStyle::Italic | FontStyle::BoldItalic => pango::Style::Italic,
        FontStyle::Normal | FontStyle::Bold => pango::Style::Normal,
    });
    description
}

/// A layout measured in image pixels. Unhinted metrics keep a block the same
/// size at every zoom and in the export.
fn layout(text: &str, font: &FontSettings, wrap: Option<f64>) -> (pango::Layout, pango::Context) {
    let context = pangocairo::FontMap::default().create_context();
    if let Ok(mut options) = cairo::FontOptions::new() {
        options.set_hint_metrics(cairo::HintMetrics::Off);
        options.set_hint_style(cairo::HintStyle::None);
        pangocairo::functions::context_set_font_options(&context, Some(&options));
    }
    let layout = pango::Layout::new(&context);
    layout.set_font_description(Some(&description(font)));
    if let Some(wrap) = wrap {
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_width(units(wrap.max(font.size)));
    }
    layout.set_text(text);
    (layout, context)
}

/// Space between the letters and the edge of the block.
pub fn text_padding(shape: TextShape, size: f64) -> (f64, f64) {
    match shape {
        TextShape::Plain | TextShape::Outline => (size * 0.25, size * 0.15),
        TextShape::Label | TextShape::Callout { .. } => (size * 0.6, size * 0.4),
    }
}

/// White or near black, whichever reads on `color`.
fn contrast(color: DrawColor) -> DrawColor {
    let luminance = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    if luminance > 0.6 {
        DrawColor::new(0.07, 0.07, 0.07, color.a)
    } else {
        DrawColor::new(1.0, 1.0, 1.0, color.a)
    }
}

/// The colour the letters themselves are painted in.
pub fn text_ink(color: DrawColor, shape: TextShape) -> DrawColor {
    match shape {
        TextShape::Plain | TextShape::Outline => color,
        TextShape::Label | TextShape::Callout { .. } => contrast(color),
    }
}

/// The pointer of a callout: where it leaves the block and where it ends.
#[derive(Debug, Clone, Copy)]
struct Pointer {
    side: Side,
    base: [Point; 2],
    tip: Point,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

fn corner_radius(frame: BoxF, size: f64) -> f64 {
    (size * 0.5).min(frame.w / 2.0).min(frame.h / 2.0)
}

fn pointer(frame: BoxF, size: f64, tip: Point) -> Option<Pointer> {
    // A tip on the block has nothing to point at.
    if frame.grow(size * 0.2, size * 0.2).contains(tip) {
        return None;
    }
    let nx = (tip.x - (frame.x + frame.w / 2.0)) / (frame.w / 2.0).max(1.0);
    let ny = (tip.y - (frame.y + frame.h / 2.0)) / (frame.h / 2.0).max(1.0);
    let side = match (nx.abs() > ny.abs(), nx > 0.0, ny > 0.0) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Bottom,
        (false, _, false) => Side::Top,
    };
    let radius = corner_radius(frame, size);
    let (start, length, along) = match side {
        Side::Top | Side::Bottom => (frame.x, frame.w, tip.x),
        Side::Left | Side::Right => (frame.y, frame.h, tip.y),
    };
    let half = (size * 0.45).min((length - radius * 2.0) / 2.0).max(1.0);
    let (low, high) = (start + radius + half, start + length - radius - half);
    let centre = if low < high {
        along.clamp(low, high)
    } else {
        start + length / 2.0
    };
    // In the order the outline is walked: clockwise.
    let base = match side {
        Side::Top => [(centre - half, frame.y), (centre + half, frame.y)],
        Side::Right => [
            (frame.right(), centre - half),
            (frame.right(), centre + half),
        ],
        Side::Bottom => [
            (centre + half, frame.bottom()),
            (centre - half, frame.bottom()),
        ],
        Side::Left => [(frame.x, centre + half), (frame.x, centre - half)],
    }
    .map(|(x, y)| Point { x, y });
    Some(Pointer { side, base, tip })
}

fn toward(from: Point, to: Point, distance: f64) -> Point {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let length = dx.hypot(dy).max(0.001);
    let t = (distance / length).min(0.5);
    Point {
        x: from.x + dx * t,
        y: from.y + dy * t,
    }
}

/// A rounded block, with the pointer drawn as part of its outline.
fn bubble_path(cr: &cairo::Context, frame: BoxF, size: f64, pointer: Option<Pointer>) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = corner_radius(frame, size);
    let (x, y, right, bottom) = (frame.x, frame.y, frame.right(), frame.bottom());
    let tail = |side: Side| {
        let Some(p) = pointer.filter(|p| p.side == side) else {
            return;
        };
        let before = toward(p.tip, p.base[0], size * 0.15);
        let after = toward(p.tip, p.base[1], size * 0.15);
        cr.line_to(p.base[0].x, p.base[0].y);
        cr.line_to(before.x, before.y);
        cr.curve_to(p.tip.x, p.tip.y, p.tip.x, p.tip.y, after.x, after.y);
        cr.line_to(p.base[1].x, p.base[1].y);
    };
    cr.new_path();
    cr.move_to(x + r, y);
    tail(Side::Top);
    cr.arc(right - r, y + r, r, -FRAC_PI_2, 0.0);
    tail(Side::Right);
    cr.arc(right - r, bottom - r, r, 0.0, FRAC_PI_2);
    tail(Side::Bottom);
    cr.arc(x + r, bottom - r, r, FRAC_PI_2, PI);
    tail(Side::Left);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn source(cr: &cairo::Context, color: DrawColor) {
    cr.set_source_rgba(color.r, color.g, color.b, color.a);
}

impl TextBlock {
    /// Lays `text` out. `wrap` is the width lines break at; without it the
    /// block is as wide as its longest line.
    pub fn new(
        position: Point,
        text: &str,
        font: &FontSettings,
        wrap: Option<f64>,
        shape: TextShape,
    ) -> Self {
        let size = font.size.max(1.0);
        let (layout, context) = layout(text, font, wrap);
        let metrics = context.metrics(Some(&description(font)), None);
        let ascent = pixels(metrics.ascent());
        let descent = pixels(metrics.descent());
        let line_height = line_height(size);

        let mut lines: Vec<Line> = layout
            .lines_readonly()
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                let start = usize::try_from(line.start_index()).unwrap_or(0);
                let end = start + usize::try_from(line.length()).unwrap_or(0);
                let width = pixels(line.extents().1.width());
                Line {
                    line,
                    start: start.min(text.len()),
                    end: end.min(text.len()),
                    x: position.x,
                    width,
                    baseline: position.y + index as f64 * line_height,
                }
            })
            .collect();

        let widest = lines.iter().map(|line| line.width).fold(0.0, f64::max);
        let right_to_left = pango::find_base_dir(text) == pango::Direction::Rtl;
        // An empty block is still wide enough to show the caret.
        let width = wrap.map_or(widest, |wrap| wrap.max(size)).max(size * 0.5);
        for line in &mut lines {
            // Left means the side lines start from.
            line.x += (width - line.width)
                * match (font.alignment, right_to_left) {
                    (TextAlignment::Center, _) => 0.5,
                    (TextAlignment::Left, false) | (TextAlignment::Right, true) => 0.0,
                    _ => 1.0,
                };
        }
        let content = BoxF {
            x: position.x,
            y: position.y - ascent - (line_height - ascent - descent) / 2.0,
            w: width,
            h: lines.len().max(1) as f64 * line_height,
        };
        let (pad_x, pad_y) = text_padding(shape, size);
        Self {
            layout,
            right_to_left,
            lines,
            text: text.to_string(),
            content,
            frame: content.grow(pad_x, pad_y),
            shape,
            font: font.clone(),
            line_height,
            underline: (
                -pixels(metrics.underline_position()),
                pixels(metrics.underline_thickness()).max(1.0),
            ),
            strikethrough: (
                -pixels(metrics.strikethrough_position()),
                pixels(metrics.strikethrough_thickness()).max(1.0),
            ),
        }
    }

    pub fn of(action: &AnnotationAction) -> Option<Self> {
        let AnnotationAction::Text {
            position,
            text,
            font,
            max_width,
            shape,
            ..
        } = action
        else {
            return None;
        };
        Some(Self::new(*position, text, font, *max_width, *shape))
    }

    /// Where the letters go.
    pub fn content(&self) -> BoxF {
        self.content
    }

    /// The content with its padding: the selection box, and a label's fill.
    pub fn frame(&self) -> BoxF {
        self.frame
    }

    /// The frame, stretched to a callout's tip.
    pub fn bounds(&self) -> BoxF {
        match self.tail() {
            Some(tip) => self.frame.including(tip),
            None => self.frame,
        }
    }

    pub fn tail(&self) -> Option<Point> {
        match self.shape {
            TextShape::Callout { tail } => Some(tail),
            _ => None,
        }
    }

    fn pointer(&self) -> Option<Pointer> {
        pointer(self.frame, self.font.size, self.tail()?)
    }

    pub fn contains(&self, p: Point, padding: f64) -> bool {
        if self.frame.grow(padding, padding).contains(p) {
            return true;
        }
        let Some(Pointer { base, tip, .. }) = self.pointer() else {
            return false;
        };
        let side = |a: Point, b: Point| (p.x - b.x) * (a.y - b.y) - (a.x - b.x) * (p.y - b.y);
        let (d1, d2, d3) = (
            side(base[0], base[1]),
            side(base[1], tip),
            side(tip, base[0]),
        );
        let negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(negative && positive)
    }

    pub fn right_to_left(&self) -> bool {
        self.right_to_left
    }

    /// One grapheme to the left or right on screen from byte `index`.
    pub fn move_sideways(&self, index: usize, right: bool) -> usize {
        let direction = if right { 1 } else { -1 };
        let (next, trailing) = self
            .layout
            .move_cursor_visually(true, index as i32, 0, direction);
        match usize::try_from(next) {
            Err(_) => 0,
            Ok(next) if next >= self.text.len() => self.text.len(),
            Ok(next) => {
                let trailing = usize::try_from(trailing).unwrap_or(0);
                next + self.text[next..]
                    .chars()
                    .take(trailing)
                    .map(char::len_utf8)
                    .sum::<usize>()
            }
        }
    }

    /// The line a caret at byte `index` stands on.
    fn line_of(&self, index: usize) -> usize {
        self.lines
            .iter()
            .rposition(|line| line.start <= index)
            .unwrap_or(0)
    }

    /// A soft wrap: the next line carries on without a newline between them.
    fn wraps(&self, line: usize) -> bool {
        self.lines
            .get(line + 1)
            .is_some_and(|next| next.start == self.lines[line].end)
    }

    fn x_at(&self, line: &Line, index: usize) -> f64 {
        let index = index.clamp(line.start, line.end);
        // The end of a line is the far edge of its last letter, on either side.
        let (at, trailing) = match self.text[line.start..index].char_indices().next_back() {
            Some((offset, _)) if index == line.end => (line.start + offset, true),
            _ => (index, false),
        };
        line.x + pixels(line.line.index_to_x(at as i32, trailing))
    }

    fn line_top(&self, line: usize) -> f64 {
        self.content.y + line as f64 * self.line_height
    }

    /// The caret before byte `index`: its x, top and height.
    pub fn caret(&self, index: usize) -> (f64, f64, f64) {
        let number = self.line_of(index);
        let x = self.lines.get(number).map_or(self.content.x, |line| {
            self.x_at(line, index).min(self.content.right())
        });
        (x, self.line_top(number), self.line_height)
    }

    /// Where a press at `p` puts the caret.
    pub fn index_at(&self, p: Point) -> usize {
        let number = ((p.y - self.content.y) / self.line_height)
            .floor()
            .clamp(0.0, self.lines.len().saturating_sub(1) as f64) as usize;
        let Some(line) = self.lines.get(number) else {
            return 0;
        };
        let hit = line.line.x_to_index(units(p.x - line.x));
        let mut index = usize::try_from(hit.index())
            .unwrap_or(0)
            .clamp(line.start, line.end);
        for _ in 0..hit.trailing() {
            index += self.text[index..].chars().next().map_or(0, char::len_utf8);
        }
        index = index.min(line.end);
        // Past the end of a wrapped line the caret would show on the next one.
        if index == line.end && self.wraps(number) {
            index = self.text[line.start..line.end]
                .char_indices()
                .next_back()
                .map_or(line.start, |(offset, _)| line.start + offset);
        }
        index
    }

    /// The bytes Home and End reach on the line holding `index`.
    pub fn line_bounds(&self, index: usize) -> (usize, usize) {
        let number = self.line_of(index);
        let Some(line) = self.lines.get(number) else {
            return (0, 0);
        };
        let end = if self.wraps(number) {
            line.start + self.text[line.start..line.end].trim_end().len()
        } else {
            line.end
        };
        (line.start, end)
    }

    /// One visual line up or down from `index`, keeping to column `x`. Returns
    /// the new position and the column to keep for the next step.
    pub fn move_vertical(&self, index: usize, x: Option<f64>, down: bool) -> (usize, f64) {
        let x = x.unwrap_or_else(|| self.caret(index).0);
        let number = self.line_of(index);
        let target = if down {
            if number + 1 >= self.lines.len() {
                return (self.text.len(), x);
            }
            number + 1
        } else {
            if number == 0 {
                return (0, x);
            }
            number - 1
        };
        let y = self.line_top(target) + self.line_height / 2.0;
        (self.index_at(Point { x, y }), x)
    }

    /// The highlight behind the selected bytes `from..to`.
    pub fn selection(&self, from: usize, to: usize) -> Vec<BoxF> {
        let mut boxes = Vec::new();
        for (number, line) in self.lines.iter().enumerate() {
            let (start, end) = (from.max(line.start), to.min(line.end));
            // A selected newline shows as a stub past the line.
            let newline = !self.wraps(number)
                && number + 1 < self.lines.len()
                && from <= line.end
                && to > line.end;
            if start >= end && !newline {
                continue;
            }
            let (a, b) = if start < end {
                let (a, b) = (self.x_at(line, start), self.x_at(line, end));
                (a.min(b), a.max(b))
            } else {
                let x = self.x_at(line, line.end);
                (x, x)
            };
            let stub = if newline { self.font.size * 0.3 } else { 0.0 };
            boxes.push(BoxF {
                x: a,
                y: self.line_top(number),
                w: b - a + stub,
                h: self.line_height,
            });
        }
        boxes
    }

    fn glyph_paths(&self, cr: &cairo::Context) {
        cr.new_path();
        for line in &self.lines {
            cr.move_to(line.x, line.baseline);
            pangocairo::functions::layout_line_path(cr, &line.line);
        }
    }

    fn glyphs(&self, cr: &cairo::Context, color: DrawColor) {
        source(cr, color);
        for line in &self.lines {
            cr.move_to(line.x, line.baseline);
            pangocairo::functions::show_layout_line(cr, &line.line);
        }
        let (underline, strikethrough) = match self.font.decoration {
            TextDecoration::None => (false, false),
            TextDecoration::Underline => (true, false),
            TextDecoration::Strikethrough => (false, true),
            TextDecoration::Both => (true, true),
        };
        for line in &self.lines {
            for (wanted, (offset, thickness)) in [
                (underline, self.underline),
                (strikethrough, self.strikethrough),
            ] {
                if wanted && line.width > 0.0 {
                    cr.rectangle(line.x, line.baseline + offset, line.width, thickness);
                    let _ = cr.fill();
                }
            }
        }
        cr.new_path();
    }

    /// Draws the block. `backing` is the plain-text background older files and
    /// the other editor can set.
    pub fn draw(
        &self,
        cr: &cairo::Context,
        color: DrawColor,
        shadow: bool,
        backing: Option<DrawColor>,
    ) {
        let _ = cr.save();
        let size = self.font.size;
        match self.shape {
            TextShape::Plain => {
                if let Some(backing) = backing {
                    let frame = self.content.grow(4.0, 4.0);
                    source(cr, backing);
                    bubble_path(cr, frame, 6.0, None);
                    let _ = cr.fill();
                }
                super::draw_shadow_layer(cr, shadow, color, |cr, color| self.glyphs(cr, color));
            }
            TextShape::Outline => {
                let halo = contrast(color);
                super::draw_shadow_layer(cr, shadow, color, |cr, ink| {
                    // The shadow is one flat shape: halo and letters together.
                    let halo = if ink == color { halo } else { ink };
                    self.glyph_paths(cr);
                    source(cr, halo);
                    cr.set_line_width(size * 0.22);
                    cr.set_line_join(cairo::LineJoin::Round);
                    cr.set_line_cap(cairo::LineCap::Round);
                    let _ = cr.stroke();
                    self.glyphs(cr, ink);
                });
            }
            TextShape::Label | TextShape::Callout { .. } => {
                let pointer = self.pointer();
                super::draw_shadow_layer(cr, shadow, color, |cr, fill| {
                    bubble_path(cr, self.frame, size, pointer);
                    source(cr, fill);
                    let _ = cr.fill();
                });
                self.glyphs(cr, contrast(color));
            }
        }
        let _ = cr.restore();
    }
}

/// What can be dragged on a selected block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextHandle {
    /// The sides set the width lines wrap at.
    Left,
    Right,
    /// The corner scales the letters with the block.
    Scale,
    /// A callout's tip.
    Tail,
}

/// Where a block's handles sit, in image pixels.
pub fn text_handles(block: &TextBlock) -> Vec<(TextHandle, Point)> {
    let frame = block.frame();
    let middle = frame.y + frame.h / 2.0;
    let mut handles = vec![
        (
            TextHandle::Left,
            Point {
                x: frame.x,
                y: middle,
            },
        ),
        (
            TextHandle::Right,
            Point {
                x: frame.right(),
                y: middle,
            },
        ),
        (
            TextHandle::Scale,
            Point {
                x: frame.right(),
                y: frame.bottom(),
            },
        ),
    ];
    match block.shape {
        TextShape::Callout { tail } => handles.push((TextHandle::Tail, tail)),
        // A label's pointer is pulled out from under it.
        TextShape::Label => handles.push((
            TextHandle::Tail,
            Point {
                x: frame.x + frame.w * 0.25,
                y: frame.bottom() + block.font.size * 0.6,
            },
        )),
        TextShape::Plain | TextShape::Outline => {}
    }
    handles
}

/// The handle a pointer's tip is dragged by, filled to stand out from the
/// others.
pub fn draw_pointer_handle(cr: &cairo::Context, at: Point, view_scale: f64) {
    let px = 1.0 / view_scale.max(0.01);
    let _ = cr.save();
    cr.new_path();
    cr.arc(at.x, at.y, 5.5 * px, 0.0, std::f64::consts::TAU);
    accent(cr, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.set_line_width(2.0 * px);
    let _ = cr.stroke();
    let _ = cr.restore();
}

fn accent(cr: &cairo::Context, alpha: f64) {
    cr.set_source_rgba(
        TEXT_EDIT_BORDER_COLOR.0,
        TEXT_EDIT_BORDER_COLOR.1,
        TEXT_EDIT_BORDER_COLOR.2,
        alpha,
    );
}

/// The selection box and handles, the same size on screen at every zoom.
pub fn draw_text_chrome(cr: &cairo::Context, block: &TextBlock, view_scale: f64) {
    let px = 1.0 / view_scale.max(0.01);
    let frame = block.frame();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(frame.x, frame.y, frame.w, frame.h);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.7);
    cr.set_line_width(3.0 * px);
    let _ = cr.stroke_preserve();
    accent(cr, 1.0);
    cr.set_line_width(1.5 * px);
    let _ = cr.stroke();

    for (handle, at) in text_handles(block) {
        if handle == TextHandle::Tail {
            draw_pointer_handle(cr, at, view_scale);
            continue;
        }
        cr.new_path();
        if handle == TextHandle::Scale {
            cr.rectangle(at.x - 5.0 * px, at.y - 5.0 * px, 10.0 * px, 10.0 * px);
        } else {
            cr.arc(at.x, at.y, 5.5 * px, 0.0, std::f64::consts::TAU);
        }
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = cr.fill_preserve();
        accent(cr, 1.0);
        cr.set_line_width(2.0 * px);
        let _ = cr.stroke();
    }
    let _ = cr.restore();
}

/// The line under text an input method is still composing.
pub fn draw_preedit_underline(
    cr: &cairo::Context,
    block: &TextBlock,
    range: (usize, usize),
    ink: DrawColor,
    view_scale: f64,
) {
    let thickness = (block.font.size * 0.05).max(1.5 / view_scale.max(0.01));
    let _ = cr.save();
    cr.new_path();
    for area in block.selection(range.0, range.1) {
        cr.rectangle(area.x, area.y + area.h * 0.9, area.w, thickness);
    }
    source(cr, DrawColor::new(ink.r, ink.g, ink.b, 1.0));
    let _ = cr.fill();
    let _ = cr.restore();
}

/// The highlight over selected letters, and the caret when it is showing.
pub fn draw_text_caret(
    cr: &cairo::Context,
    block: &TextBlock,
    selection: (usize, usize),
    caret: Option<usize>,
    ink: DrawColor,
    view_scale: f64,
) {
    let px = 1.0 / view_scale.max(0.01);
    let _ = cr.save();
    cr.new_path();
    for area in block.selection(selection.0, selection.1) {
        cr.rectangle(area.x, area.y, area.w, area.h);
    }
    accent(cr, 0.35);
    let _ = cr.fill();
    if let Some(caret) = caret {
        let (x, top, height) = block.caret(caret);
        let width = (block.font.size * 0.06).max(2.0 * px);
        source(cr, DrawColor::new(ink.r, ink.g, ink.b, 1.0));
        cr.rectangle(x - width / 2.0, top + height * 0.08, width, height * 0.84);
        let _ = cr.fill();
    }
    let _ = cr.restore();
}

pub fn draw_text_edit_border(context: &cairo::Context, bounds: &TextEditBounds, view_scale: f64) {
    let scale = view_scale.max(0.01);
    let _ = context.save();

    let rect = &bounds.rect;
    let x = rect.x as f64;
    let y = rect.y as f64;
    let width = rect.width as f64;
    let height = rect.height as f64;

    // Draw rounded rectangle border
    context.set_source_rgba(
        TEXT_EDIT_BORDER_COLOR.0,
        TEXT_EDIT_BORDER_COLOR.1,
        TEXT_EDIT_BORDER_COLOR.2,
        1.0,
    );
    context.set_line_width(TEXT_EDIT_BORDER_WIDTH / scale);

    let radius = TEXT_EDIT_BORDER_RADIUS;
    context.new_path();
    context.move_to(x + radius, y);
    context.line_to(x + width - radius, y);
    context.arc(
        x + width - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    context.line_to(x + width, y + height - radius);
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    context.line_to(x + radius, y + height);
    context.arc(
        x + radius,
        y + height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    context.line_to(x, y + radius);
    context.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        -std::f64::consts::FRAC_PI_2,
    );
    context.close_path();

    let _ = context.stroke();
    let _ = context.restore();
}

/// The box the other editor keeps around a committed block.
pub fn text_action_bounds(
    context: &cairo::Context,
    position: Point,
    text: &str,
    font: &FontSettings,
    max_width: Option<f64>,
) -> TextEditBounds {
    let padding_x = 10.0;
    let padding_y = 8.0;
    // The same width the block is drawn at, so the box fits what is on screen.
    let content_width =
        max_width.unwrap_or_else(|| measure_text_width(context, text, font).max(font.size * 1.8));
    let layout = layout_wrapped_text(context, text, font, content_width);
    let line_height = line_height(font.size);
    let width = (layout.max_width + padding_x * 2.0).max(font.size * 1.8);
    let height =
        (layout.lines.len().max(1) as f64 * line_height + font.size * 0.2 + padding_y * 2.0)
            .max(44.0);
    let top_left = Point {
        x: position.x,
        y: position.y - font.size - padding_y,
    };
    TextEditBounds::new(top_left, width, height)
}

pub fn draw_text_edit_handles(
    context: &cairo::Context,
    bounds: &TextEditBounds,
    active_handle: Option<MoveHandle>,
    view_scale: f64,
) {
    let scale = view_scale.max(0.01);
    let _ = context.save();

    // Draw move handles (left and right circles)
    for (handle, center) in &bounds.move_handles {
        let is_active = active_handle.as_ref().is_some_and(|h| *h == *handle);
        let radius = MOVE_HANDLE_RADIUS + if is_active { 1.0 } else { 0.0 };

        // White outline. `arc()` line-to's the current point if a path is open.
        context.new_path();
        context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        context.set_line_width(MOVE_HANDLE_OUTLINE_WIDTH / scale);
        context.arc(
            center.x,
            center.y,
            radius / scale,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = context.stroke();

        // Blue fill
        context.set_source_rgba(
            TEXT_EDIT_BORDER_COLOR.0,
            TEXT_EDIT_BORDER_COLOR.1,
            TEXT_EDIT_BORDER_COLOR.2,
            1.0,
        );
        context.arc(
            center.x,
            center.y,
            (radius - MOVE_HANDLE_OUTLINE_WIDTH) / scale,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = context.fill();
    }

    // Draw resize handle (bottom-right box)
    if let Some((_, resize_pos)) = &bounds.resize_handle {
        let size = RESIZE_HANDLE_SIZE;
        let half = size / 2.0;

        // White outline
        context.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        context.set_line_width(MOVE_HANDLE_OUTLINE_WIDTH / scale);
        context.rectangle(
            resize_pos.x - half / scale,
            resize_pos.y - half / scale,
            size / scale,
            size / scale,
        );
        let _ = context.stroke();

        // Blue fill
        context.set_source_rgba(
            TEXT_EDIT_BORDER_COLOR.0,
            TEXT_EDIT_BORDER_COLOR.1,
            TEXT_EDIT_BORDER_COLOR.2,
            1.0,
        );
        context.rectangle(
            resize_pos.x - half / scale + MOVE_HANDLE_OUTLINE_WIDTH / scale,
            resize_pos.y - half / scale + MOVE_HANDLE_OUTLINE_WIDTH / scale,
            (size - MOVE_HANDLE_OUTLINE_WIDTH * 2.0) / scale,
            (size - MOVE_HANDLE_OUTLINE_WIDTH * 2.0) / scale,
        );
        let _ = context.fill();
    }

    let _ = context.restore();
}

pub fn measure_text_width(_: &cairo::Context, text: &str, font: &FontSettings) -> f64 {
    pixels(layout(text, font, None).0.extents().1.width())
}

#[derive(Debug, Clone)]
pub struct TextLayoutLine {
    pub text: String,
    pub start_char: usize,
    pub end_char: usize,
}

#[derive(Debug, Clone)]
pub struct TextLayout {
    pub lines: Vec<TextLayoutLine>,
    pub max_width: f64,
}

pub fn layout_wrapped_text(
    _: &cairo::Context,
    text: &str,
    font: &FontSettings,
    max_width: f64,
) -> TextLayout {
    let allowed = max_width.max(font.size).max(1.0);
    let mut widest: f64 = 0.0;
    let (layout, _context) = layout(text, font, Some(allowed));
    let lines = layout
        .lines_readonly()
        .into_iter()
        .map(|line| {
            let start = usize::try_from(line.start_index())
                .unwrap_or(0)
                .min(text.len());
            let end = (start + usize::try_from(line.length()).unwrap_or(0)).min(text.len());
            widest = widest.max(pixels(line.extents().1.width()));
            let start_char = text[..start].chars().count();
            TextLayoutLine {
                start_char,
                end_char: start_char + text[start..end].chars().count(),
                text: text[start..end].to_string(),
            }
        })
        .collect();
    TextLayout {
        lines,
        max_width: widest.min(allowed),
    }
}

/// One line with its baseline at `position`.
pub fn draw_text(
    context: &cairo::Context,
    position: Point,
    text: &str,
    color: DrawColor,
    font: &FontSettings,
) {
    draw_wrapped_text(context, position, text, color, font, None);
}

pub fn draw_wrapped_text(
    context: &cairo::Context,
    position: Point,
    text: &str,
    color: DrawColor,
    font: &FontSettings,
    max_width: Option<f64>,
) {
    TextBlock::new(position, text, font, max_width, TextShape::Plain)
        .draw(context, color, false, None);
}

pub fn cursor_position_for_text_point(
    context: &cairo::Context,
    bounds: &TextEditBounds,
    text: &str,
    font: &FontSettings,
    point: Point,
) -> usize {
    let padding_x = 10.0;
    let padding_y = 8.0;
    let line_height = line_height(font.size);
    let content_width = (bounds.rect.width as f64 - padding_x * 2.0).max(1.0);
    let layout = layout_wrapped_text(context, text, font, content_width);

    if layout.lines.is_empty() {
        return 0;
    }

    let relative_y = (point.y - bounds.rect.y as f64 - padding_y).max(0.0);
    let line_index =
        ((relative_y / line_height).floor() as usize).min(layout.lines.len().saturating_sub(1));
    let line = &layout.lines[line_index];
    let relative_x = (point.x - bounds.rect.x as f64 - padding_x).max(0.0);

    let mut best_position = line.start_char;
    let mut best_distance = f64::INFINITY;
    let char_count = line.text.chars().count();

    for column in 0..=char_count {
        let prefix: String = line.text.chars().take(column).collect();
        let caret_x = measure_text_width(context, &prefix, font);
        let distance = (caret_x - relative_x).abs();
        if distance < best_distance {
            best_distance = distance;
            best_position = line.start_char + column;
        }
    }

    best_position.min(text.chars().count())
}

pub fn draw_active_text_input(
    context: &cairo::Context,
    bounds: &TextEditBounds,
    text: &str,
    cursor_position: usize,
    cursor_visible: bool,
    color: DrawColor,
    font: &FontSettings,
) {
    let _ = context.save();

    // Inset the clip rect by the border half-width so text is always drawn
    // inside the border stroke, never underneath it.
    let inset = TEXT_EDIT_BORDER_WIDTH / 2.0 + 1.0;
    context.rectangle(
        bounds.rect.x as f64 + inset,
        bounds.rect.y as f64 + inset,
        (bounds.rect.width.max(1) as f64 - inset * 2.0).max(1.0),
        (bounds.rect.height.max(1) as f64 - inset * 2.0).max(1.0),
    );
    context.clip();

    let padding_x = 10.0;
    let padding_y = 8.0;
    let line_height = line_height(font.size);
    let content_width = (bounds.rect.width as f64 - padding_x * 2.0).max(1.0);
    let layout = layout_wrapped_text(context, text, font, content_width);
    let clamped_cursor = cursor_position.min(text.chars().count());
    let mut cursor_line = 0usize;
    let mut cursor_column = 0usize;
    let text_block_height = (layout.lines.len().max(1) as f64 * line_height).max(line_height);
    // Center the text block vertically within the inner content area (inset from border).
    let inner_height = (bounds.rect.height as f64 - inset * 2.0).max(1.0);
    let vertical_offset = ((inner_height - text_block_height) / 2.0).max(padding_y);
    let baseline_offset =
        font.size + ((line_height - font.size) / 2.0).max(0.0) - (font.size * 0.12);

    for (index, line) in layout.lines.iter().enumerate() {
        let baseline_y = bounds.rect.y as f64
            + inset
            + vertical_offset
            + baseline_offset
            + index as f64 * line_height;
        draw_text(
            context,
            Point {
                x: bounds.rect.x as f64 + padding_x,
                y: baseline_y,
            },
            &line.text,
            color,
            font,
        );

        if clamped_cursor >= line.start_char && clamped_cursor <= line.end_char {
            cursor_line = index;
            cursor_column = clamped_cursor.saturating_sub(line.start_char);
        }
    }

    if cursor_visible {
        let line = layout
            .lines
            .get(cursor_line)
            .or_else(|| layout.lines.last());
        let prefix: String = line
            .map(|line| line.text.chars().take(cursor_column).collect())
            .unwrap_or_default();
        let cursor_x =
            bounds.rect.x as f64 + padding_x + measure_text_width(context, &prefix, font);
        let top = bounds.rect.y as f64 + inset + vertical_offset + cursor_line as f64 * line_height;
        let bottom = top + font.size.max(line_height - 2.0);
        context.set_source_rgba(color.r, color.g, color.b, color.a.max(0.8));
        context.set_line_width((font.size * 0.04).max(1.5));
        context.move_to(cursor_x, top);
        context.line_to(cursor_x, bottom);
        let _ = context.stroke();
    }

    let _ = context.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> cairo::Context {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).expect("surface");
        cairo::Context::new(&surface).expect("context")
    }

    fn font() -> FontSettings {
        FontSettings {
            family: "Sans".into(),
            size: 24.0,
            style: FontStyle::Normal,
            decoration: TextDecoration::None,
            alignment: TextAlignment::Left,
        }
    }

    const ORIGIN: Point = Point { x: 100.0, y: 200.0 };

    fn block(text: &str, wrap: Option<f64>, shape: TextShape) -> TextBlock {
        TextBlock::new(ORIGIN, text, &font(), wrap, shape)
    }

    /// The pixels a block paints, as the box around them.
    fn painted(block: &TextBlock) -> BoxF {
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 800, 600).expect("surface");
        {
            let cr = cairo::Context::new(&surface).expect("context");
            block.draw(&cr, DrawColor::new(1.0, 0.0, 0.0, 1.0), false, None);
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("data");
        let (mut left, mut top, mut right, mut bottom) = (800, 600, 0, 0);
        for y in 0..600usize {
            for x in 0..800usize {
                if data[y * stride + x * 4 + 3] > 0 {
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x + 1);
                    bottom = bottom.max(y + 1);
                }
            }
        }
        BoxF {
            x: left as f64,
            y: top as f64,
            w: right.saturating_sub(left) as f64,
            h: bottom.saturating_sub(top) as f64,
        }
    }

    #[test]
    fn the_selection_box_covers_every_painted_pixel() {
        for wrap in [None, Some(150.0), Some(60.0)] {
            for family in ["Sans", "Monospace", "Serif"] {
                for shape in [TextShape::Plain, TextShape::Outline, TextShape::Label] {
                    let mut font = font();
                    font.family = family.into();
                    let block = TextBlock::new(ORIGIN, "godwin mayodi gjpq", &font, wrap, shape);
                    let (ink, frame) = (painted(&block), block.frame().grow(1.0, 1.0));
                    assert!(
                        ink.x >= frame.x
                            && ink.y >= frame.y
                            && ink.right() <= frame.right()
                            && ink.bottom() <= frame.bottom(),
                        "{family} {wrap:?} {shape:?}: painted {ink:?} outside {frame:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_callout_paints_to_its_tip_and_hit_tests_the_pointer() {
        let tip = Point { x: 260.0, y: 320.0 };
        let callout = block("Pointy note", None, TextShape::Callout { tail: tip });
        let ink = painted(&callout);
        assert!(ink.bottom() > tip.y - 6.0, "{ink:?}");
        assert!(callout.bounds().contains(tip));
        let frame = callout.frame();
        let halfway = Point {
            x: (tip.x + frame.x + frame.w / 2.0) / 2.0,
            y: frame.bottom() + 2.0,
        };
        assert!(
            callout.contains(
                Point {
                    x: tip.x - 1.0,
                    y: tip.y - 2.0
                },
                3.0
            ) || callout.contains(halfway, 3.0)
        );
        assert!(!callout.contains(Point { x: 101.0, y: 318.0 }, 0.0));
    }

    #[test]
    fn a_tip_inside_the_block_draws_no_pointer() {
        let inside = block(
            "Pointy note",
            None,
            TextShape::Callout {
                tail: Point { x: 120.0, y: 195.0 },
            },
        );
        assert!(inside.pointer().is_none());
    }

    #[test]
    fn carets_and_presses_agree_on_wrapped_and_broken_lines() {
        let text = "godwin mayodi\nis here";
        for wrap in [None, Some(110.0)] {
            let block = block(text, wrap, TextShape::Plain);
            for (index, _) in text.char_indices() {
                let (x, top, height) = block.caret(index);
                let found = block.index_at(Point {
                    x: x + 0.1,
                    y: top + height / 2.0,
                });
                // A trailing space at a wrap has no width of its own.
                let at_wrap = block.caret(found) == block.caret(index);
                assert!(found == index || at_wrap, "{wrap:?}: {index} -> {found}");
            }
        }
    }

    #[test]
    fn home_end_and_vertical_moves_follow_visual_lines() {
        let block = block("alpha beta gamma", Some(80.0), TextShape::Plain);
        let (start, end) = block.line_bounds(1);
        assert_eq!(start, 0);
        assert_eq!(&"alpha beta gamma"[start..end], "alpha");
        let (below, column) = block.move_vertical(2, None, true);
        assert!(below >= "alpha ".len());
        let (back, _) = block.move_vertical(below, Some(column), false);
        assert_eq!(back, 2);
        assert_eq!(block.move_vertical(2, None, false).0, 0);
    }

    #[test]
    fn selection_covers_each_line_it_crosses() {
        let block = block("one\ntwo\nthree", None, TextShape::Plain);
        assert!(block.selection(2, 2).is_empty());
        let boxes = block.selection(1, 10);
        assert_eq!(boxes.len(), 3);
        assert!(boxes.windows(2).all(|pair| pair[0].y < pair[1].y));
    }

    #[test]
    fn alignment_moves_short_lines_inside_the_block() {
        let mut font = font();
        let text = "a longer line\nx";
        let left = TextBlock::new(ORIGIN, text, &font, None, TextShape::Plain)
            .caret(14)
            .0;
        font.alignment = TextAlignment::Right;
        let right = TextBlock::new(ORIGIN, text, &font, None, TextShape::Plain);
        assert!(right.caret(14).0 > left + 50.0);
        assert!(right.caret(15).0 <= right.content().right() + 0.01);
    }

    #[test]
    fn wraps_at_word_boundaries() {
        let context = context();
        let font = font();
        let text = "godwin mayodi is the best in the world";
        let width = measure_text_width(&context, "godwin mayodi is", &font) + 2.0;
        let layout = layout_wrapped_text(&context, text, &font, width);
        assert!(layout.lines.len() > 1);
        let joined: String = layout.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(joined, text);
        for pair in layout.lines.windows(2) {
            assert_eq!(pair[0].end_char, pair[1].start_char);
            assert!(
                pair[0].text.ends_with(' '),
                "{:?} breaks mid-word",
                pair[0].text
            );
        }
        for line in &layout.lines {
            assert!(measure_text_width(&context, line.text.trim_end(), &font) <= width);
        }
    }

    #[test]
    fn breaks_a_word_wider_than_the_line_by_characters() {
        let context = context();
        let font = font();
        let text = "supercalifragilistic";
        let width = measure_text_width(&context, "superca", &font) + 1.0;
        let layout = layout_wrapped_text(&context, text, &font, width);
        assert!(layout.lines.len() > 1);
        let joined: String = layout.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(joined, text);
        for line in &layout.lines {
            assert!(!line.text.is_empty());
            assert!(measure_text_width(&context, &line.text, &font) <= width);
        }
    }

    #[test]
    fn newlines_and_empty_text_keep_their_char_ranges() {
        let context = context();
        let font = font();
        let ranges = |text: &str| {
            layout_wrapped_text(&context, text, &font, 1000.0)
                .lines
                .iter()
                .map(|line| (line.text.clone(), line.start_char, line.end_char))
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges(""), vec![(String::new(), 0, 0)]);
        assert_eq!(
            ranges("a\n"),
            vec![("a".to_string(), 0, 1), (String::new(), 2, 2)]
        );
        assert_eq!(
            ranges("a\nb"),
            vec![("a".to_string(), 0, 1), ("b".to_string(), 2, 3)]
        );
    }
}
