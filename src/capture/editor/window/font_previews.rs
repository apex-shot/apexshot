//! Motion's left panel. Both galleries use the same text as the canvas.
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionTextAlignment, MotionTextAnimation as Effect, MotionTextSegment, TextDirection,
    TextMovement, TextOrder, TextScale,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;
use gtk4::{
    glib, prelude::*, Box as GtkBox, Button, DrawingArea, Label, Orientation, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct Preset {
    count: usize,
    serif: bool,
}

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
            line.format.alignment = MotionTextAlignment::Center;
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
    pub timing: GtkBox,
    pub presets: Vec<(Preset, Button)>,
    pub effects: Vec<(Effect, ToggleButton)>,
    pub scale: Vec<(TextScale, ToggleButton)>,
    pub direction: Vec<(TextDirection, ToggleButton)>,
    pub order: Vec<(TextOrder, ToggleButton)>,
    pub strength: FillSlider,
    pub stagger: FillSlider,
    heading: Label,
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
    button.add_css_class("editor-font-preview-tile");
    button.add_css_class("editor-motion-effect-tile");
    button.set_hexpand(true);
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk4::accessible::Property::Label(name)]);
    let overlay = gtk4::Overlay::new();
    let area = DrawingArea::new();
    area.set_can_target(false);
    let label = Label::new(Some(name));
    label.set_halign(gtk4::Align::Center);
    label.set_single_line_mode(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let check = gtk4::Image::from_icon_name(super::icon_names::custom::CHECK_SYMBOLIC);
    check.add_css_class("editor-motion-effect-check");
    check.set_pixel_size(12);
    check.set_halign(gtk4::Align::End);
    check.set_can_target(false);
    if compact {
        button.add_css_class("editor-effect-none");
        area.set_content_width(16);
        area.set_content_height(16);
        area.set_valign(gtk4::Align::Center);
        area.set_draw_func(|area, cr, _, _| {
            let color = area.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                1.0,
            );
            cr.set_line_width(1.3);
            cr.arc(8.0, 8.0, 6.5, 0.0, std::f64::consts::TAU);
            cr.move_to(3.4, 3.4);
            cr.line_to(12.6, 12.6);
            let _ = cr.stroke();
        });
        let row = GtkBox::new(Orientation::Horizontal, 6);
        row.set_halign(gtk4::Align::Center);
        row.append(&area);
        row.append(&label);
        overlay.set_child(Some(&row));
        check.set_valign(gtk4::Align::Center);
        check.set_margin_end(4);
    } else {
        area.set_hexpand(true);
        area.set_content_height(126);
        overlay.set_child(Some(&area));
        label.add_css_class("editor-font-preview-effect-label");
        label.set_valign(gtk4::Align::Center);
        label.set_margin_top(48);
        label.set_can_target(false);
        overlay.add_overlay(&label);
        check.set_valign(gtk4::Align::Start);
        check.set_margin_top(6);
        check.set_margin_end(6);
    }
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

impl Gallery {
    pub(super) fn new(phase: Rc<Cell<u8>>) -> Self {
        let styles = GtkBox::new(Orientation::Vertical, 8);
        let animations = GtkBox::new(Orientation::Vertical, 8);
        for panel in [&styles, &animations] {
            panel.add_css_class("editor-inspector-placeholder-shell");
        }
        let section_heading = |caption: &str| {
            let label = Label::new(Some(&t(caption)));
            label.set_xalign(0.0);
            label.add_css_class("editor-background-section-title");
            label
        };
        styles.append(&section_heading("Text styles"));
        let heading = Label::new(None);
        heading.set_xalign(0.0);
        heading.add_css_class("editor-inspector-title");
        animations.append(&heading);
        let options = GtkBox::new(Orientation::Vertical, 8);
        animations.append(&options);
        let divider = gtk4::Separator::new(Orientation::Horizontal);
        divider.set_margin_top(6);
        divider.set_margin_bottom(6);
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
        let timing = GtkBox::new(Orientation::Vertical, 8);
        let order = choice_row(
            &timing,
            &[
                (TextOrder::Forward, "→", "Forward"),
                (TextOrder::Reverse, "←", "Reverse"),
                (TextOrder::Center, "≡", "Center out"),
                (TextOrder::Shuffle, "⤨", "Shuffle"),
            ],
        );
        let stagger =
            FillSlider::new_with_value_text(&t("Effect stagger"), |v, _, _| format!("{v:.0}ms"));
        stagger.set_range(0.0, 100.0);
        stagger.set_increments(1.0, 10.0);
        timing.append(&stagger.widget());
        let source = Rc::new(RefCell::new(example_lines()));
        let mut previews = Vec::new();
        let mut presets = Vec::new();
        for count in 1..=3 {
            for serif in [false, true] {
                let preset = Preset { count, serif };
                let area = DrawingArea::new();
                area.set_content_height(62);
                area.set_draw_func({
                    let source = source.clone();
                    move |area, cr, w, h| {
                        let lines = preset.lines(&source.borrow());
                        super::motion_render::paint_text_tile(cr, w, h, &lines, None, area.color());
                    }
                });
                let button = Button::new();
                button.add_css_class("editor-font-preview-tile");
                button.add_css_class("editor-text-preset");
                button.set_child(Some(&area));
                button.set_tooltip_text(Some(&format!(
                    "{} · {}",
                    t(["Title", "Title and subtitle", "Heading, title and subtitle"][count - 1]),
                    if serif { "Serif" } else { "Sans" }
                )));
                styles.append(&button);
                presets.push((preset, button));
                previews.push(area);
            }
        }
        let mut effects = Vec::new();
        let mut first: Option<ToggleButton> = None;
        for effect in Effect::ALL {
            let (button, area, caption) = effect_tile(&t(effect.label()), effect == Effect::None);
            if let Some(first) = &first {
                button.set_group(Some(first));
            } else {
                first = Some(button.clone());
            }
            animations.append(&button);
            effects.push((effect, button.clone()));
            if effect == Effect::None {
                continue;
            }
            let hover = Rc::new(Cell::new(None::<Instant>));
            area.set_draw_func({
                let source = source.clone();
                let hover = hover.clone();
                let phase = phase.clone();
                move |area, cr, w, h| {
                    let sample = hover
                        .get()
                        .map(|start| (effect, phase.get(), start.elapsed().as_secs_f64()));
                    // Reserve the caption band at rest, then use the full tile on hover.
                    let height = if sample.is_none() { h - 32 } else { h };
                    super::motion_render::paint_text_tile(
                        cr,
                        w,
                        height,
                        &source.borrow(),
                        sample,
                        area.color(),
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
        Self {
            styles,
            animations,
            timing,
            presets,
            effects,
            scale,
            direction,
            order,
            strength,
            stagger,
            heading,
            source,
            previews,
        }
    }

    pub(super) fn refresh(&self, segments: &[MotionTextSegment], selected: usize) {
        let mut source = self.source.borrow_mut();
        source.clear();
        if let Some(text) = segments.get(selected) {
            source.extend(
                segments
                    .iter()
                    .filter(|s| s.same_group(text) && !s.is_disabled && !s.text.trim().is_empty())
                    .cloned(),
            );
        }
        if source.is_empty() {
            *source = example_lines();
        }
        for area in &self.previews {
            area.queue_draw();
        }
    }

    pub(super) fn sync(&self, phase: u8, movement: TextMovement) {
        self.heading.set_label(&t([
            "Enter Animations",
            "Emphasis Animations",
            "Exit Animations",
        ][phase as usize]));
        for (value, button) in &self.scale {
            button.set_active(*value == movement.scale);
        }
        for (value, button) in &self.direction {
            button.set_active(*value == movement.direction);
        }
        for (value, button) in &self.order {
            button.set_active(*value == movement.order);
        }
        self.strength.set_value(f64::from(movement.strength));
        self.strength.set_sensitive(
            movement.direction != TextDirection::None || movement.scale != TextScale::None,
        );
        self.stagger.set_value(f64::from(movement.stagger_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
