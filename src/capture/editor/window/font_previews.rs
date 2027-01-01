//! Motion's left panel. Both galleries use the same text as the canvas.
use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionEdgeAnimation, MotionTextAnimation as Effect, MotionTextSegment, TextDirection,
    TextMovement, TextScale,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;
use cairo::{Context, FontSlant, FontWeight, LineCap, LineJoin, Operator};
use gtk4::{gdk, glib, prelude::*, Box as GtkBox, DrawingArea, Label, Orientation, ToggleButton};
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;
use std::time::Instant;

#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) struct Preset {
    count: usize,
    serif: bool,
}

#[cfg(test)]
impl Preset {
    pub(super) fn lines(self, source: &[MotionTextSegment]) -> Vec<MotionTextSegment> {
        let Some(first) = source.first() else {
            return vec![];
        };
        let title = source
            .iter()
            .max_by(|a, b| a.size.total_cmp(&b.size))
            .unwrap_or(first);
        let others: Vec<_> = source
            .iter()
            .filter(|line| !std::ptr::eq(*line, title))
            .collect();
        let mut result = Vec::new();
        let mut add = |original: Option<&MotionTextSegment>,
                       fallback: &str,
                       family: &str,
                       ratio: f64,
                       bold: bool| {
            let mut line = original.unwrap_or(title).clone();
            if original.is_none() {
                line.text = t(fallback);
            }
            line.format.font_family = family.to_owned();
            line.format.bold = bold;
            line.format.alignment = crate::recording::editor::model::MotionTextAlignment::Center;
            line.size = (title.size * ratio).max(0.5);
            result.push(line);
        };
        if self.count == 3 {
            add(
                if others.len() > 1 {
                    others.first().copied()
                } else {
                    None
                },
                "A new chapter",
                if self.serif { "Monospace" } else { "Serif" },
                0.52,
                false,
            );
        }
        add(
            Some(title),
            "",
            if self.serif { "Serif" } else { "Sans" },
            1.0,
            true,
        );
        if self.count >= 2 {
            add(
                others.last().copied(),
                "Add a subtitle",
                if self.serif { "Sans" } else { "Monospace" },
                0.58,
                false,
            );
        }
        result
    }
}

#[derive(Clone)]
pub(super) struct Gallery {
    pub styles: GtkBox,
    pub animations: GtkBox,
    pub effects: Vec<(u8, Effect, ToggleButton)>,
    pub scale: Vec<(TextScale, ToggleButton)>,
    pub direction: Vec<(TextDirection, ToggleButton)>,
    pub strength: FillSlider,
    heading: Label,
    options: GtkBox,
    phase_boxes: Vec<GtkBox>,
    last_controls: Rc<Cell<Option<(u8, TextMovement)>>>,
    source: Rc<RefCell<Vec<MotionTextSegment>>>,
    previews: Vec<DrawingArea>,
}

fn choice_row<T: Copy>(parent: &GtkBox, choices: &[(T, &str, &str)]) -> Vec<(T, ToggleButton)> {
    let row = GtkBox::new(Orientation::Horizontal, 0);
    row.add_css_class("editor-border-corner-row");
    row.add_css_class("editor-movement-options");
    row.set_homogeneous(true);
    let mut first: Option<ToggleButton> = None;
    let mut buttons = Vec::new();
    for &(value, icon, name) in choices {
        let button = ToggleButton::new();
        if choices.len() == 3 {
            let label = Label::new(Some(&t(name)));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            button.set_child(Some(&label));
        } else {
            let glyph = Label::new(Some(icon));
            glyph.add_css_class("editor-movement-glyph");
            button.set_child(Some(&glyph));
        }
        button.add_css_class("editor-border-corner-option");
        button.set_tooltip_text(Some(&t(name)));
        button.update_property(&[gtk4::accessible::Property::Label(&t(name))]);
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            first = Some(button.clone());
        }
        row.append(&button);
        buttons.push((value, button));
    }
    parent.append(&row);
    buttons
}

/// Shared selection, caption and compact None row for both animation galleries.
pub(super) fn effect_tile(name: &str, compact: bool) -> (ToggleButton, DrawingArea, Label) {
    let button = ToggleButton::new();
    button.set_hexpand(true);
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk4::accessible::Property::Label(name)]);
    let label = Label::new(Some(name));
    label.set_halign(gtk4::Align::Center);
    label.set_single_line_mode(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    if compact {
        // Match the left sidebar's Background None row: one centered label
        // that turns the selection orange instead of a ring and checkmark.
        button.add_css_class("editor-motion-none-row");
        button.set_child(Some(&label));
        return (button, DrawingArea::new(), label);
    }
    button.add_css_class("editor-font-preview-tile");
    button.add_css_class("editor-motion-effect-tile");
    let overlay = gtk4::Overlay::new();
    let area = DrawingArea::new();
    area.set_can_target(false);
    area.set_hexpand(true);
    area.set_content_height(ui_px(126.0));
    let check = gtk4::Image::from_icon_name(super::icon_names::custom::CHECK_SYMBOLIC);
    check.add_css_class("editor-motion-effect-check");
    check.set_pixel_size(ui_px(12.0));
    check.set_halign(gtk4::Align::End);
    check.set_can_target(false);
    overlay.set_child(Some(&area));
    label.add_css_class("editor-font-preview-effect-label");
    label.set_valign(gtk4::Align::Center);
    label.set_margin_top(ui_px(48.0));
    label.set_can_target(false);
    overlay.add_overlay(&label);
    check.set_valign(gtk4::Align::Start);
    check.set_margin_top(ui_px(6.0));
    check.set_margin_end(ui_px(6.0));
    overlay.add_overlay(&check);
    button
        .bind_property("active", &check, "visible")
        .sync_create()
        .build();
    button.set_child(Some(&overlay));
    (button, area, label)
}

// Preview-only content. Never insert the example into the user's timeline.
fn example_lines() -> Vec<MotionTextSegment> {
    let mut motion = crate::recording::editor::model::MotionState::default();
    motion.add_text_at(0.0);
    motion.text_segments
}

/// The previews show the text being edited as soon as it has content; an
/// empty or brand-new title keeps the neutral Title placeholder.
pub(in crate::capture::editor) fn preview_lines(
    segments: &[MotionTextSegment],
    selected: usize,
) -> Vec<MotionTextSegment> {
    let mut source = Vec::new();
    if let Some(text) = segments.get(selected) {
        source.extend(
            segments
                .iter()
                .filter(|s| s.same_group(text) && !s.is_disabled && !s.text.trim().is_empty())
                .cloned(),
        );
    }
    if source.is_empty() {
        source = example_lines();
    }
    source
}

impl Gallery {
    pub(super) fn new(_phase: Rc<Cell<u8>>) -> Self {
        let styles = GtkBox::new(Orientation::Vertical, 8);
        let animations = GtkBox::new(Orientation::Vertical, 8);
        for panel in [&styles, &animations] {
            panel.add_css_class("editor-inspector-placeholder-shell");
            panel.add_css_class("editor-motion-inspector");
        }
        let section_heading = |caption: &str| {
            let label = Label::new(Some(&t(caption)));
            label.set_xalign(0.0);
            label.add_css_class("editor-background-section-title");
            label
        };
        let heading = Label::new(None);
        heading.set_xalign(0.0);
        heading.add_css_class("editor-inspector-title");
        animations.append(&heading);
        let options = GtkBox::new(Orientation::Vertical, 8);
        animations.append(&options);
        let divider = gtk4::Separator::new(Orientation::Horizontal);
        divider.set_margin_top(ui_px(6.0));
        divider.set_margin_bottom(ui_px(6.0));
        animations.append(&divider);
        animations.append(&section_heading("Effects"));
        options.append(&section_heading("Scale"));
        let scale = choice_row(
            &options,
            &[
                (TextScale::None, "⊘", "None"),
                (TextScale::Up, "↗", "Grow"),
                (TextScale::Down, "↙", "Shrink"),
            ],
        );
        options.append(&section_heading("Direction"));
        let direction = choice_row(
            &options,
            &[
                (TextDirection::None, "–", "No movement"),
                (TextDirection::Left, "←", "Left"),
                (TextDirection::Right, "→", "Right"),
                (TextDirection::Up, "↑", "Up"),
                (TextDirection::Down, "↓", "Down"),
            ],
        );
        let strength =
            FillSlider::new_with_value_text(&t("Strength"), |v, _, _| format!("{v:.0}%"));
        strength.set_range(0.0, 100.0);
        strength.set_increments(1.0, 5.0);
        options.append(&strength.widget());
        let (none_button, _none_area, _none_caption) = effect_tile(&t(Effect::None.label()), true);
        animations.append(&none_button);
        let source = Rc::new(RefCell::new(example_lines()));
        let mut previews = Vec::new();
        let mut effects = vec![(0u8, Effect::None, none_button.clone())];
        let mut phase_boxes = Vec::new();
        for phase_index in 0..=2u8 {
            let list = GtkBox::new(Orientation::Vertical, 8);
            list.set_visible(phase_index == 0);
            animations.append(&list);
            phase_boxes.push(list.clone());
            for &effect in Effect::phase_animations(phase_index) {
                if effect == Effect::None {
                    continue;
                }
                let (button, area, caption) = effect_tile(&t(effect.label()), false);
                button.set_group(Some(&none_button));
                list.append(&button);
                effects.push((phase_index, effect, button.clone()));
                let hover = Rc::new(Cell::new(None::<Instant>));
                area.set_draw_func({
                    let source = source.clone();
                    let hover = hover.clone();
                    let button = button.downgrade();
                    move |area, cr, w, h| {
                        let full = area.color();
                        if let Some(start) = hover.get() {
                            // Hover plays the real animation at full strength,
                            // like the Motion Enter/Exit gallery tiles.
                            let sample = (effect, phase_index, start.elapsed().as_secs_f64());
                            super::motion_render::paint_text_tile(
                                cr,
                                w,
                                h,
                                &source.borrow(),
                                Some(sample),
                                full,
                            );
                            return;
                        }
                        // At rest the preview sits faded behind a centered glyph
                        // and its caption, so the gallery reads as icons first and
                        // comes alive under the pointer.
                        let selected = button.upgrade().is_some_and(|button| button.is_active());
                        let faded = if selected { 0.35 } else { 0.14 };
                        let _ = cr.push_group();
                        super::motion_render::paint_text_tile(
                            cr,
                            w,
                            h,
                            &source.borrow(),
                            None,
                            full,
                        );
                        let _ = cr.pop_group_to_source();
                        let _ = cr.paint_with_alpha(faded);
                        paint_text_effect_glyph(
                            cr,
                            effect,
                            f64::from(w) / 2.0,
                            f64::from(h) / 2.0 - 9.0,
                            (f64::from(h) * 0.22).clamp(18.0, 26.0),
                            full,
                        );
                    }
                });
                let pointer = gtk4::EventControllerMotion::new();
                pointer.connect_enter({
                    let hover = hover.clone();
                    let area = area.clone();
                    let caption = caption.clone();
                    move |_, _, _| {
                        caption.set_visible(false);
                        let start = Instant::now();
                        hover.set(Some(start));
                        let hover = hover.clone();
                        let area = area.downgrade();
                        glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
                            let Some(area) = area.upgrade() else {
                                return glib::ControlFlow::Break;
                            };
                            if hover.get() != Some(start) || !area.is_mapped() {
                                return glib::ControlFlow::Break;
                            }
                            area.queue_draw();
                            glib::ControlFlow::Continue
                        });
                    }
                });
                let reset = {
                    let area = area.clone();
                    move || {
                        hover.set(None);
                        caption.set_visible(true);
                        area.queue_draw();
                    }
                };
                pointer.connect_leave({
                    let reset = reset.clone();
                    move |_| reset()
                });
                button.connect_unmap(move |_| reset());
                button.add_controller(pointer);
                previews.push(area);
            }
        }
        let preview_handles: Vec<_> = previews.iter().map(DrawingArea::downgrade).collect();
        for (_, _, button) in &effects {
            button.connect_toggled({
                let preview_handles = preview_handles.clone();
                move |_| {
                    for area in preview_handles
                        .iter()
                        .filter_map(gtk4::glib::WeakRef::upgrade)
                    {
                        area.queue_draw();
                    }
                }
            });
        }
        Self {
            styles,
            animations,
            effects,
            scale,
            direction,
            strength,
            heading,
            options,
            phase_boxes,
            last_controls: Rc::new(Cell::new(None)),
            source,
            previews,
        }
    }

    pub(super) fn refresh(&self, segments: &[MotionTextSegment], selected: usize) {
        let lines = preview_lines(segments, selected);
        if *self.source.borrow() == lines {
            return;
        }
        *self.source.borrow_mut() = lines;
        for area in &self.previews {
            area.queue_draw();
        }
    }

    pub(super) fn sync(&self, phase: u8, movement: TextMovement) {
        let controls = Some((phase, movement));
        if self.last_controls.replace(controls) == controls {
            return;
        }
        self.heading.set_label(&t([
            "Enter Animations",
            "Emphasis Animations",
            "Exit Animations",
        ][phase as usize]));
        self.options.set_visible(phase != 1);
        for (index, list) in self.phase_boxes.iter().enumerate() {
            list.set_visible(index == phase as usize);
        }
        for (value, button) in &self.scale {
            button.set_active(*value == movement.scale);
        }
        for (value, button) in &self.direction {
            button.set_active(*value == movement.direction);
        }
        self.strength.set_value(f64::from(movement.strength));
        self.strength.set_sensitive(
            movement.direction != TextDirection::None || movement.scale != TextScale::None,
        );
        for area in &self.previews {
            area.queue_draw();
        }
    }
}

pub(in crate::capture::editor) const EFFECTS: [MotionEdgeAnimation; 14] = [
    MotionEdgeAnimation::None,
    MotionEdgeAnimation::Fade,
    MotionEdgeAnimation::Focus,
    MotionEdgeAnimation::ZoomIn,
    MotionEdgeAnimation::ZoomOut,
    MotionEdgeAnimation::Left,
    MotionEdgeAnimation::Right,
    MotionEdgeAnimation::Top,
    MotionEdgeAnimation::Bottom,
    MotionEdgeAnimation::Rise,
    MotionEdgeAnimation::Drop,
    MotionEdgeAnimation::Pop,
    MotionEdgeAnimation::Emerge,
    MotionEdgeAnimation::Reveal,
];

pub(in crate::capture::editor) fn effect_label(effect: MotionEdgeAnimation) -> &'static str {
    match effect {
        MotionEdgeAnimation::None => "None",
        MotionEdgeAnimation::Fade => "Fade",
        MotionEdgeAnimation::Focus => "Focus",
        MotionEdgeAnimation::ZoomIn => "Zoom In",
        MotionEdgeAnimation::ZoomOut => "Zoom Out",
        MotionEdgeAnimation::Left => "Left",
        MotionEdgeAnimation::Right => "Right",
        MotionEdgeAnimation::Top => "Top",
        MotionEdgeAnimation::Bottom => "Bottom",
        MotionEdgeAnimation::Rise => "Rise",
        MotionEdgeAnimation::Drop => "Drop",
        MotionEdgeAnimation::Pop => "Pop",
        MotionEdgeAnimation::Emerge => "Emerge",
        MotionEdgeAnimation::Reveal => "Reveal",
    }
}

pub(in crate::capture::editor) fn effect_glyph(effect: MotionEdgeAnimation) -> Effect {
    // Use the same visual vocabulary in both animation pickers, without
    // coupling the camera's playback or persisted effects to text.
    match effect {
        MotionEdgeAnimation::None => Effect::None,
        MotionEdgeAnimation::Fade => Effect::Fade,
        MotionEdgeAnimation::Focus => Effect::Focus,
        MotionEdgeAnimation::ZoomIn => Effect::ZoomIn,
        MotionEdgeAnimation::ZoomOut => Effect::ZoomOut,
        MotionEdgeAnimation::Left => Effect::SlideFromRight,
        MotionEdgeAnimation::Right => Effect::SlideFromLeft,
        MotionEdgeAnimation::Top => Effect::FadeUp,
        MotionEdgeAnimation::Bottom => Effect::FadeDown,
        MotionEdgeAnimation::Rise => Effect::Lift,
        MotionEdgeAnimation::Drop => Effect::Sink,
        MotionEdgeAnimation::Pop => Effect::Pop,
        MotionEdgeAnimation::Emerge => Effect::Twinkle,
        MotionEdgeAnimation::Reveal => Effect::Reveal,
    }
}

fn set_source(cr: &Context, color: gdk::RGBA, alpha: f64) {
    cr.set_source_rgba(
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
        f64::from(color.alpha()) * alpha,
    );
}

fn arrow(cr: &Context, x1: f64, y1: f64, x2: f64, y2: f64) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let length = dx.hypot(dy).max(f64::EPSILON);
    let (ux, uy) = (dx / length, dy / length);
    let (px, py) = (-uy, ux);
    cr.move_to(x1, y1);
    cr.line_to(x2, y2);
    cr.move_to(x2 - ux * 4.2 + px * 3.2, y2 - uy * 4.2 + py * 3.2);
    cr.line_to(x2, y2);
    cr.line_to(x2 - ux * 4.2 - px * 3.2, y2 - uy * 4.2 - py * 3.2);
}

/// A 24px line icon for each text animation, drawn in the same stroke
/// language as the Motion Enter/Exit gallery's effect glyphs.
pub(in crate::capture::editor) fn paint_text_effect_glyph(
    cr: &Context,
    effect: Effect,
    cx: f64,
    cy: f64,
    size: f64,
    color: gdk::RGBA,
) {
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.scale(size / 24.0, size / 24.0);
    cr.translate(-12.0, -12.0);
    cr.new_path();
    cr.set_line_width(ui_px_f(1.7));
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    set_source(cr, color, 1.0);
    match effect {
        Effect::None => {
            cr.arc(12.0, 12.0, 8.5, 0.0, TAU);
            cr.move_to(6.0, 6.0);
            cr.line_to(18.0, 18.0);
        }
        Effect::Fade => {
            set_source(cr, color, 1.0);
            for row in 0..5 {
                for col in 0..5 {
                    let x = 4.2 + f64::from(col) * 3.9;
                    let y = 4.2 + f64::from(row) * 3.9;
                    let distance = ((x - 12.0).powi(2) + (y - 12.0).powi(2)).sqrt();
                    let radius = (1.25 - distance * 0.085).clamp(0.45, 1.25);
                    cr.arc(x, y, radius, 0.0, TAU);
                    let _ = cr.fill();
                }
            }
            let _ = cr.restore();
            return;
        }
        Effect::Typewriter | Effect::TypewriterOut => {
            cr.move_to(3.5, 19.0);
            cr.line_to(8.5, 5.5);
            cr.line_to(13.5, 19.0);
            cr.move_to(5.4, 14.3);
            cr.line_to(11.6, 14.3);
            cr.move_to(17.5, 4.5);
            cr.line_to(17.5, 19.5);
            cr.move_to(15.0, 4.5);
            cr.line_to(20.0, 4.5);
            cr.move_to(15.0, 19.5);
            cr.line_to(20.0, 19.5);
        }
        Effect::Focus => {
            cr.arc(12.0, 12.0, 8.6, 0.0, TAU);
            for blade in 0..6 {
                let angle = f64::from(blade) * TAU / 6.0 + 0.35;
                let outer = (12.0 + angle.cos() * 8.4, 12.0 + angle.sin() * 8.4);
                let inner_angle = angle + 1.05;
                let inner = (
                    12.0 + inner_angle.cos() * 3.4,
                    12.0 + inner_angle.sin() * 3.4,
                );
                cr.move_to(outer.0, outer.1);
                cr.line_to(inner.0, inner.1);
            }
        }
        Effect::Pop | Effect::PopOut => {
            cr.move_to(5.5, 20.0);
            cr.curve_to(6.5, 12.0, 7.5, 6.0, 10.0, 6.0);
            cr.curve_to(11.6, 6.0, 12.0, 10.5, 14.5, 10.5);
            cr.curve_to(16.0, 10.5, 17.0, 9.5, 18.5, 8.5);
        }
        Effect::Cascade | Effect::CascadeOut => arrow(cr, 12.0, 4.5, 12.0, 19.5),
        Effect::ScatterIn | Effect::ScatterOut => {
            cr.move_to(2.5, 21.5);
            cr.line_to(20.5, 3.5);
            cr.move_to(14.0, 3.5);
            cr.line_to(20.5, 3.5);
            cr.line_to(20.5, 10.0);
            cr.move_to(2.5, 2.5);
            cr.line_to(20.5, 20.5);
            cr.move_to(20.5, 14.0);
            cr.line_to(20.5, 20.5);
            cr.line_to(14.0, 20.5);
        }
        Effect::Reveal => {
            cr.move_to(3.0, 12.0);
            cr.curve_to(7.0, 5.5, 17.0, 5.5, 21.0, 12.0);
            cr.curve_to(17.0, 18.5, 7.0, 18.5, 3.0, 12.0);
            cr.close_path();
            cr.new_sub_path();
            cr.arc(12.0, 12.0, 2.6, 0.0, TAU);
            let _ = cr.stroke();
            cr.arc(12.0, 12.0, 1.0, 0.0, TAU);
            let _ = cr.fill();
            let _ = cr.restore();
            return;
        }
        Effect::FadeUp => arrow(cr, 12.0, 20.0, 12.0, 4.5),
        Effect::FadeDown => arrow(cr, 12.0, 4.0, 12.0, 19.5),
        Effect::SlideFromRight => arrow(cr, 20.0, 12.0, 4.0, 12.0),
        Effect::SlideFromLeft => arrow(cr, 4.0, 12.0, 20.0, 12.0),
        Effect::SlideBottom | Effect::Lift => {
            set_source(cr, color, 1.0);
            cr.arc(12.0, 12.0, 8.8, 0.0, TAU);
            let _ = cr.fill();
            cr.set_operator(Operator::Clear);
            cr.set_source_rgba(0.0, 0.0, 0.0, 1.0);
            cr.move_to(12.0, 16.5);
            cr.line_to(12.0, 7.5);
            cr.move_to(8.7, 10.8);
            cr.line_to(12.0, 7.5);
            cr.line_to(15.3, 10.8);
            let _ = cr.stroke();
            cr.set_operator(Operator::Over);
            let _ = cr.restore();
            return;
        }
        Effect::SlideTop | Effect::Sink => {
            cr.arc(12.0, 12.0, 8.6, 0.0, TAU);
            arrow(cr, 12.0, 7.5, 12.0, 16.0);
        }
        Effect::ZoomIn | Effect::ZoomOut => {
            cr.arc(10.5, 10.5, 6.2, 0.0, TAU);
            cr.move_to(15.0, 15.0);
            cr.line_to(20.2, 20.2);
            cr.move_to(7.5, 10.5);
            cr.line_to(13.5, 10.5);
            if effect == Effect::ZoomIn {
                cr.move_to(10.5, 7.5);
                cr.line_to(10.5, 13.5);
            }
        }
        Effect::LettersRise | Effect::LettersSink => {
            cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
            cr.set_font_size(ui_px_f(14.5));
            cr.move_to(2.6, 18.2);
            let _ = cr.show_text("Aa");
            let _ = cr.restore();
            return;
        }
        Effect::Wave => {
            cr.move_to(3.0, 7.0);
            cr.line_to(12.5, 7.0);
            cr.curve_to(16.0, 7.0, 18.5, 9.5, 18.5, 13.0);
            cr.line_to(18.5, 20.5);
        }
        Effect::Shimmer => {
            let sparkle = |cx: f64, cy: f64, radius: f64| {
                cr.move_to(cx, cy - radius);
                cr.curve_to(
                    cx + radius * 0.12,
                    cy - radius * 0.25,
                    cx + radius * 0.25,
                    cy - radius * 0.12,
                    cx + radius,
                    cy,
                );
                cr.curve_to(
                    cx + radius * 0.25,
                    cy + radius * 0.12,
                    cx + radius * 0.12,
                    cy + radius * 0.25,
                    cx,
                    cy + radius,
                );
                cr.curve_to(
                    cx - radius * 0.12,
                    cy + radius * 0.25,
                    cx - radius * 0.25,
                    cy + radius * 0.12,
                    cx - radius,
                    cy,
                );
                cr.curve_to(
                    cx - radius * 0.25,
                    cy - radius * 0.12,
                    cx - radius * 0.12,
                    cy - radius * 0.25,
                    cx,
                    cy - radius,
                );
                cr.close_path();
            };
            set_source(cr, color, 1.0);
            sparkle(15.0, 9.0, 5.6);
            let _ = cr.fill();
            sparkle(7.5, 17.0, 3.0);
            let _ = cr.fill();
            let _ = cr.restore();
            return;
        }
        Effect::Twinkle => {
            set_source(cr, color, 1.0);
            cr.move_to(12.0, 3.0);
            cr.curve_to(12.7, 8.0, 15.5, 11.0, 21.0, 12.0);
            cr.curve_to(15.5, 13.0, 12.7, 16.0, 12.0, 21.0);
            cr.curve_to(11.3, 16.0, 8.5, 13.0, 3.0, 12.0);
            cr.curve_to(8.5, 11.0, 11.3, 8.0, 12.0, 3.0);
            cr.close_path();
            let _ = cr.fill();
            let _ = cr.restore();
            return;
        }
        Effect::Pulse => {
            cr.set_line_width(ui_px_f(2.0));
            for ray in 0..8 {
                let angle = f64::from(ray) * TAU / 8.0;
                cr.move_to(12.0 + angle.cos() * 5.6, 12.0 + angle.sin() * 5.6);
                cr.line_to(12.0 + angle.cos() * 9.0, 12.0 + angle.sin() * 9.0);
            }
        }
        Effect::Grow => {
            arrow(cr, 10.5, 13.0, 19.5, 4.0);
            arrow(cr, 13.0, 11.0, 4.0, 20.0);
        }
        Effect::Shrink => {
            arrow(cr, 20.0, 3.5, 13.0, 10.5);
            arrow(cr, 3.5, 20.0, 10.5, 13.0);
        }
        Effect::Expand => {
            arrow(cr, 11.0, 13.0, 20.0, 4.0);
            arrow(cr, 13.0, 11.0, 4.0, 20.0);
        }
    }
    let _ = cr.stroke();
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_lines_follow_the_edited_text_and_fall_back_to_title() {
        let fallback = preview_lines(&[], 0);
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].text, "Title");

        let mut motion = crate::recording::editor::model::MotionState::default();
        motion.add_text_at(0.0);
        let index = motion.selected_text.expect("selected title");
        assert_eq!(preview_lines(&motion.text_segments, index)[0].text, "Title");
        motion.set_selected_text_value("My headline".into());
        let lines = preview_lines(&motion.text_segments, index);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "My headline");

        motion.add_text_line();
        let second = motion.selected_text.expect("second line");
        motion.set_selected_text_value("Subtitle".into());
        let lines = preview_lines(&motion.text_segments, second);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "My headline");
        assert_eq!(lines[1].text, "Subtitle");
    }

    #[test]
    fn every_preset_has_visible_example_text_without_a_timeline_clip() {
        let sample = example_lines();
        for count in 1..=3 {
            for serif in [false, true] {
                let lines = Preset { count, serif }.lines(&sample);
                assert_eq!(lines.len(), count);
                assert!(lines.iter().all(|line| !line.text.trim().is_empty()));
            }
        }
    }
}
