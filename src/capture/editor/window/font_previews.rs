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
    row.set_homogeneous(true);
    let mut first: Option<ToggleButton> = None;
    let mut buttons = Vec::new();
    for &(value, icon, name) in choices {
        let button = ToggleButton::new();
        let content = GtkBox::new(Orientation::Vertical, 3);
        content.append(&Label::new(Some(icon)));
        if choices.len() == 3 {
            let label = Label::new(Some(&t(name)));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            content.append(&label);
        }
        button.set_child(Some(&content));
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

fn icon(effect: Effect) -> &'static str {
    match effect {
        Effect::None => "⊘",
        Effect::Fade => "◐",
        Effect::Typewriter => "A│",
        Effect::Focus => "◎",
        Effect::Pop => "↟",
        Effect::Cascade => "⇣",
        Effect::ScatterIn => "⤢",
        Effect::Reveal => "◉",
        Effect::FadeUp => "⇡",
        Effect::FadeDown => "⇣",
        Effect::SlideFromLeft => "→",
        Effect::SlideFromRight => "←",
        Effect::SlideTop => "↓",
        Effect::SlideBottom => "↑",
        Effect::ZoomIn => "⊕",
        Effect::ZoomOut => "⊖",
        Effect::LettersRise => "Aa↑",
    }
}

impl Gallery {
    pub(super) fn new(phase: Rc<Cell<u8>>) -> Self {
        let styles = GtkBox::new(Orientation::Vertical, 8);
        let animations = GtkBox::new(Orientation::Vertical, 8);
        for panel in [&styles, &animations] {
            panel.add_css_class("editor-inspector-placeholder-shell");
        }
        let heading = Label::new(None);
        heading.set_xalign(0.0);
        heading.add_css_class("editor-inspector-title");
        animations.append(&heading);
        let movement = Label::new(Some(&t("Animation Movement")));
        movement.set_xalign(0.0);
        movement.add_css_class("editor-background-section-title");
        animations.append(&movement);
        let options = GtkBox::new(Orientation::Vertical, 6);
        animations.append(&options);
        let divider = gtk4::Separator::new(Orientation::Horizontal);
        divider.set_margin_top(6);
        divider.set_margin_bottom(6);
        animations.append(&divider);
        let scale = choice_row(
            &options,
            &[
                (TextScale::None, "⊘", "None"),
                (TextScale::Up, "↗", "Scale Up"),
                (TextScale::Down, "↙", "Scale Down"),
            ],
        );
        let direction = choice_row(
            &options,
            &[
                (TextDirection::None, "⊘", "No movement"),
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
        let source = Rc::new(RefCell::new(Vec::<MotionTextSegment>::new()));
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
            let button = ToggleButton::new();
            button.add_css_class("editor-font-preview-tile");
            if let Some(first) = &first {
                button.set_group(Some(first));
            } else {
                first = Some(button.clone());
            }
            let content = GtkBox::new(Orientation::Vertical, 4);
            let area = DrawingArea::new();
            area.set_content_height(60);
            let hover = Rc::new(Cell::new(None::<Instant>));
            area.set_draw_func({
                let source = source.clone();
                let hover = hover.clone();
                let phase = phase.clone();
                move |area, cr, w, h| {
                    let sample = hover
                        .get()
                        .map(|start| (effect, phase.get(), start.elapsed().as_secs_f64()));
                    super::motion_render::paint_text_tile(
                        cr,
                        w,
                        h,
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
                move |_, _, _| {
                    if effect == Effect::None {
                        return;
                    }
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
            pointer.connect_leave({
                let area = area.clone();
                move |_| {
                    hover.set(None);
                    area.queue_draw();
                }
            });
            button.add_controller(pointer);
            content.append(&area);
            content.append(&Label::new(Some(&format!(
                "{}  {}",
                icon(effect),
                t(effect.label())
            ))));
            button.set_child(Some(&content));
            animations.append(&button);
            previews.push(area);
            effects.push((effect, button));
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
                    .filter(|s| s.same_group(text) && !s.is_disabled)
                    .cloned(),
            );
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
