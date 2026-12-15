use gtk4::{
    prelude::*, Align, Box as GtkBox, Button, DrawingArea, Image, Label, Orientation, PolicyType,
    Popover, ScrolledWindow, SearchEntry,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::i18n::t;
use crate::recording::editor::window::custom_wallpaper_popover::{
    build_compact_color_picker, ColorPicker,
};

type FontChanged = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
type ColorChanged = Rc<RefCell<Option<Rc<dyn Fn((u8, u8, u8))>>>>;

#[derive(Clone)]
struct FontEntry {
    name: String,
    category: &'static str,
    summary: String,
}

#[derive(Clone)]
pub(in crate::capture::editor::window) struct MotionFontPicker {
    button: Button,
    label: Label,
    list: GtkBox,
    entries: Rc<Vec<FontEntry>>,
    selected: Rc<RefCell<String>>,
    changed: FontChanged,
}

impl MotionFontPicker {
    pub(super) fn new() -> Self {
        use pango::prelude::FontMapExt;
        let mut entries = Vec::new();
        for family in pangocairo::FontMap::default().list_families() {
            let name = family.name().to_string();
            if !is_listed_font(&name) {
                continue;
            }
            let category = if family.is_monospace() {
                "Monospace"
            } else if is_serif_font(&name) {
                "Serif"
            } else {
                "Sans Serif"
            };
            let summary = font_family_style_summary(&family);
            entries.push(FontEntry {
                name,
                category,
                summary,
            });
        }
        entries.sort_by(|left, right| {
            font_category_order(left.category)
                .cmp(&font_category_order(right.category))
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        let entries = Rc::new(entries);
        let button = Button::new();
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.add_css_class("editor-tool-button");
        button.add_css_class("editor-motion-font-button");
        button.set_tooltip_text(Some(&t("Font family")));
        let content = GtkBox::new(Orientation::Horizontal, 10);
        content.set_valign(Align::Center);
        let glyph = Label::new(Some("Aa"));
        glyph.add_css_class("editor-motion-font-glyph");
        glyph.set_valign(Align::Center);
        let names = GtkBox::new(Orientation::Vertical, 0);
        names.set_valign(Align::Center);
        names.set_hexpand(true);
        let title = Label::new(Some(&t("Font")));
        title.add_css_class("editor-motion-font-title");
        title.set_xalign(0.0);
        title.set_halign(Align::Start);
        let label = Label::new(Some(crate::typography::UI_FONT_FAMILY));
        label.add_css_class("editor-motion-font-family");
        label.set_xalign(0.0);
        label.set_halign(Align::Start);
        label.set_hexpand(true);
        label.set_max_width_chars(14);
        label.set_ellipsize(pango::EllipsizeMode::End);
        names.append(&title);
        names.append(&label);
        let arrow = Image::from_icon_name(super::super::icon_names::CHEVRON_DOWN_REGULAR);
        arrow.set_pixel_size(12);
        content.append(&glyph);
        content.append(&names);
        content.append(&arrow);
        button.set_child(Some(&content));

        let popover = Popover::new();
        popover.add_css_class("editor-popover");
        popover.add_css_class("editor-motion-font-popover");
        popover.set_has_arrow(false);
        popover.set_autohide(true);
        popover.set_parent(&button);
        let body = GtkBox::new(Orientation::Vertical, 4);
        body.set_width_request(228);
        let search = SearchEntry::new();
        search.add_css_class("editor-motion-font-search");
        search.set_placeholder_text(Some(&t("Search fonts…")));
        search.set_search_delay(0);
        body.append(&search);
        let list = GtkBox::new(Orientation::Vertical, 0);
        list.add_css_class("editor-popover-list");
        let empty = Label::new(Some(&t("No fonts found")));
        empty.add_css_class("editor-inspector-placeholder");
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        empty.set_visible(false);
        let scroll = ScrolledWindow::new();
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_max_content_height(236);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(&list));
        body.append(&scroll);
        body.append(&empty);
        popover.set_child(Some(&body));

        let selected = Rc::new(RefCell::new(crate::typography::UI_FONT_FAMILY.to_string()));
        let changed: FontChanged = Rc::new(RefCell::new(None));
        let choose: Rc<dyn Fn(String)> = {
            let selected = selected.clone();
            let changed = changed.clone();
            let label = label.downgrade();
            let list = list.downgrade();
            let entries = entries.clone();
            Rc::new(move |family| {
                if *selected.borrow() == family {
                    return;
                }
                *selected.borrow_mut() = family.clone();
                if let Some(label) = label.upgrade() {
                    label.set_text(&family);
                }
                if let Some(list) = list.upgrade() {
                    super::super::sync_text_option_selection(
                        &list,
                        entries.iter().position(|entry| entry.name == family),
                    );
                }
                if let Some(callback) = changed.borrow().as_ref() {
                    callback(family);
                }
            })
        };
        let mut rows: Vec<(String, usize, gtk4::glib::WeakRef<Button>)> = Vec::new();
        let mut category_headings: Vec<(usize, &'static str, gtk4::glib::WeakRef<Label>)> =
            Vec::new();
        let mut current_category = "";
        let mut category_index = 0usize;
        for entry in entries.iter() {
            if entry.category != current_category {
                current_category = entry.category;
                let heading = Label::new(Some(&t(entry.category)));
                heading.add_css_class("editor-motion-font-category");
                if entry.category != "Sans Serif" {
                    heading.add_css_class("editor-motion-font-category-divider");
                }
                heading.set_xalign(0.0);
                list.append(&heading);
                category_headings.push((category_index, entry.category, heading.downgrade()));
                category_index += 1;
            }
            let index = category_index - 1;
            let name = Label::new(Some(&entry.name));
            name.add_css_class("editor-motion-font-option-name");
            name.set_xalign(0.0);
            name.set_max_width_chars(20);
            name.set_ellipsize(pango::EllipsizeMode::End);
            let name_attributes = gtk4::pango::AttrList::new();
            name_attributes.insert(gtk4::pango::AttrString::new_family(&entry.name));
            name_attributes.insert(gtk4::pango::AttrSize::new_size_absolute(
                15 * gtk4::pango::SCALE,
            ));
            name.set_attributes(Some(&name_attributes));
            let style = Label::new(Some(&entry.summary));
            style.add_css_class("editor-motion-font-option-style");
            style.set_xalign(0.0);
            style.set_max_width_chars(22);
            style.set_ellipsize(pango::EllipsizeMode::End);
            let text_box = GtkBox::new(Orientation::Vertical, 1);
            text_box.set_hexpand(true);
            text_box.set_valign(Align::Center);
            text_box.append(&name);
            text_box.append(&style);
            let check = Image::from_icon_name(super::super::icon_names::custom::CHECK_SYMBOLIC);
            check.set_pixel_size(11);
            check.add_css_class("editor-text-inspector-check");
            check.set_visible(entry.name == crate::typography::UI_FONT_FAMILY);
            let row = GtkBox::new(Orientation::Horizontal, 6);
            row.set_valign(Align::Center);
            row.append(&text_box);
            row.append(&check);
            let option = Button::builder()
                .has_frame(false)
                .css_classes([
                    "editor-popover-list-item",
                    "flat",
                    "editor-text-inspector-option",
                    "editor-motion-font-option",
                ])
                .child(&row)
                .build();
            option.set_size_request(-1, 42);
            option.update_property(&[gtk4::accessible::Property::Label(&entry.name)]);
            option.connect_clicked({
                let choose = choose.clone();
                let family = entry.name.clone();
                let popover = popover.downgrade();
                move |_| {
                    choose(family.clone());
                    if let Some(popover) = popover.upgrade() {
                        popover.popdown();
                    }
                }
            });
            list.append(&option);
            rows.push((entry.name.clone(), index, option.downgrade()));
        }
        search.connect_search_changed({
            let empty = empty.downgrade();
            let category_headings = category_headings.clone();
            move |entry| {
                let query = entry.text();
                let mut found = false;
                let mut category_found = vec![false; category_headings.len()];
                for (family, category, row) in &rows {
                    if let Some(row) = row.upgrade() {
                        let matches = font_matches_query(family, &query);
                        row.set_visible(matches);
                        if matches {
                            found = true;
                            if let Some(flag) = category_found.get_mut(*category) {
                                *flag = true;
                            }
                        }
                    }
                }
                for (category, _name, heading) in &category_headings {
                    if let Some(heading) = heading.upgrade() {
                        heading.set_visible(*category_found.get(*category).unwrap_or(&false));
                    }
                }
                if let Some(empty) = empty.upgrade() {
                    empty.set_visible(!found);
                }
            }
        });
        search.connect_activate({
            let choose = choose.clone();
            let popover = popover.downgrade();
            let entries = entries.clone();
            move |entry| {
                let query = entry.text();
                if query.trim().is_empty() {
                    return;
                }
                if let Some(entry) = entries
                    .iter()
                    .find(|entry| font_matches_query(&entry.name, &query))
                {
                    choose(entry.name.clone());
                    if let Some(popover) = popover.upgrade() {
                        popover.popdown();
                    }
                }
            }
        });
        popover.connect_show({
            let search = search.downgrade();
            move |_| {
                if let Some(search) = search.upgrade() {
                    search.set_text("");
                }
            }
        });
        popover.connect_map({
            let search = search.downgrade();
            move |_| {
                if let Some(search) = search.upgrade() {
                    search.grab_focus();
                }
            }
        });
        button.connect_clicked(move |_| popover.popup());
        super::super::sync_text_option_selection(
            &list,
            entries
                .iter()
                .position(|entry| entry.name == crate::typography::UI_FONT_FAMILY),
        );
        Self {
            button,
            label,
            list,
            entries,
            selected,
            changed,
        }
    }

    pub(super) fn widget(&self) -> Button {
        self.button.clone()
    }

    pub(in crate::capture::editor::window) fn set_family(&self, family: &str) {
        if *self.selected.borrow() == family {
            return;
        }
        *self.selected.borrow_mut() = family.to_string();
        self.label.set_text(family);
        super::super::sync_text_option_selection(
            &self.list,
            self.entries.iter().position(|entry| entry.name == family),
        );
    }

    pub(super) fn connect_changed(&self, callback: impl Fn(String) + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(callback));
    }
}

fn font_category_order(category: &str) -> u8 {
    match category {
        "Serif" => 1,
        "Monospace" => 2,
        _ => 0,
    }
}

fn is_listed_font(name: &str) -> bool {
    if name.starts_with("Noto ") {
        return matches!(
            name,
            "Noto Sans"
                | "Noto Serif"
                | "Noto Mono"
                | "Noto Sans Mono"
                | "Noto Sans Display"
                | "Noto Serif Display"
                | "Noto Color Emoji"
                | "Noto Emoji"
        );
    }
    if matches!(
        name,
        "Sans"
            | "Serif"
            | "Monospace"
            | "System-ui"
            | "Droid Sans Fallback"
            | "Standard Symbols PS"
            | "D050000L"
    ) {
        return false;
    }
    !name
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_lowercase())
}

fn is_serif_font(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower.contains("sans") || lower.contains("mono") || lower.contains("gothic") {
        return false;
    }
    [
        "serif",
        "roman",
        "times",
        "georgia",
        "caslon",
        "garamond",
        "baskerville",
        "slab",
        "cambria",
        "palatino",
        "bookman",
        "playfair",
        "cormorant",
        "p052",
        "c059",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn face_weight(name: &str) -> Option<u16> {
    let name = name.to_lowercase();
    for (token, weight) in [
        ("extralight", 200),
        ("ultralight", 200),
        ("extrabold", 800),
        ("ultrabold", 800),
        ("semibold", 600),
        ("demibold", 600),
        ("thin", 100),
        ("light", 300),
        ("medium", 500),
        ("bold", 700),
        ("black", 900),
        ("heavy", 900),
        ("regular", 400),
        ("normal", 400),
        ("book", 400),
    ] {
        if name.contains(token) {
            return Some(weight);
        }
    }
    None
}

fn weight_label(weight: u16) -> &'static str {
    match weight {
        0..=149 => "Thin",
        150..=249 => "ExtraLight",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "SemiBold",
        650..=749 => "Bold",
        750..=849 => "ExtraBold",
        _ => "Black",
    }
}

fn font_family_style_summary(family: &pango::FontFamily) -> String {
    let weights: Vec<u16> = family
        .list_faces()
        .iter()
        .filter_map(|face| face_weight(&face.face_name()))
        .collect();
    let Some(minimum) = weights.iter().min().copied() else {
        return "Regular".to_string();
    };
    let maximum = weights.iter().max().copied().unwrap_or(minimum);
    if minimum == maximum {
        weight_label(minimum).to_string()
    } else {
        format!("{} - {}", weight_label(minimum), weight_label(maximum))
    }
}

fn font_matches_query(family: &str, query: &str) -> bool {
    let family = family.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| family.contains(word))
}

#[derive(Clone)]
pub(in crate::capture::editor::window) struct MotionTextColorPicker {
    row: GtkBox,
    trigger: Button,
    swatch: DrawingArea,
    value: Rc<Cell<(u8, u8, u8)>>,
    picker: ColorPicker,
    changed: ColorChanged,
}

impl MotionTextColorPicker {
    pub(super) fn new() -> Self {
        let row = GtkBox::new(Orientation::Horizontal, 0);
        row.add_css_class("recording-editor-bg-custom-row");
        row.add_css_class("editor-text-color-picker-row");
        row.set_halign(Align::Center);
        row.set_valign(Align::Center);
        let trigger = Button::new();
        trigger.set_has_frame(false);
        trigger.add_css_class("recording-editor-bg-custom-edit");
        trigger.add_css_class("editor-color-swatch");
        trigger.add_css_class("editor-text-color-custom");
        trigger.set_halign(Align::Center);
        trigger.set_valign(Align::Center);
        trigger.set_tooltip_text(Some(&t("Custom color")));
        trigger.update_property(&[gtk4::accessible::Property::Label(&t("Custom color"))]);
        let swatch = DrawingArea::new();
        swatch.add_css_class("recording-editor-bg-custom-swatch");
        swatch.set_content_width(22);
        swatch.set_content_height(22);
        swatch.set_halign(Align::Center);
        swatch.set_valign(Align::Center);
        swatch.set_can_target(false);
        let value = Rc::new(Cell::new((255, 255, 255)));
        swatch.set_draw_func(move |_, context, width, height| {
                let w = f64::from(width.max(1));
                let h = f64::from(height.max(1));
                let (cx, cy) = (w * 0.5, h * 0.5);
                let radius = (w.min(h) * 0.5) - 0.5;
                let colors = [
                    (1.0, 0.25, 0.25),
                    (1.0, 0.68, 0.18),
                    (1.0, 0.9, 0.2),
                    (0.26, 0.8, 0.45),
                    (0.18, 0.72, 0.9),
                    (0.38, 0.42, 0.95),
                    (0.82, 0.3, 0.86),
                ];
                for (index, &(r, g, b)) in colors.iter().enumerate() {
                    let start = index as f64 * std::f64::consts::TAU / colors.len() as f64;
                    let end = (index + 1) as f64 * std::f64::consts::TAU / colors.len() as f64;
                    context.move_to(cx, cy);
                    context.arc(cx, cy, radius, start, end + 0.01);
                    context.close_path();
                    context.set_source_rgb(r, g, b);
                    context.fill().ok();
                }
            });
        trigger.set_child(Some(&swatch));
        let edit = trigger.clone();
        row.append(&trigger);

        let changed: ColorChanged = Rc::new(RefCell::new(None));
        let edited = Rc::new(Cell::new(false));
        let repaint: Rc<RefCell<Option<std::rc::Weak<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let get_color: Rc<dyn Fn() -> (u8, u8, u8)> = {
            let value = value.clone();
            Rc::new(move || value.get())
        };
        let set_color: Rc<dyn Fn((u8, u8, u8))> = {
            let value = value.clone();
            let edited = edited.clone();
            Rc::new(move |rgb| edited.set(value.replace(rgb) != rgb))
        };
        let notify: Rc<dyn Fn()> = {
            let value = value.clone();
            let edited = edited.clone();
            let changed = changed.clone();
            let swatch = swatch.downgrade();
            let repaint = repaint.clone();
            Rc::new(move || {
                if edited.replace(false) {
                    if let Some(callback) = changed.borrow().as_ref() {
                        callback(value.get());
                    }
                }
                if let Some(swatch) = swatch.upgrade() {
                    swatch.queue_draw();
                }
                if let Some(repaint) =
                    repaint.borrow().as_ref().and_then(std::rc::Weak::upgrade)
                {
                    repaint();
                }
            })
        };
        let eyedrop: Rc<dyn Fn()> = {
            let set_color = set_color.clone();
            let notify = notify.clone();
            Rc::new(move || {
                let set_color = set_color.clone();
                let notify = notify.clone();
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let picked = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .ok()
                        .and_then(|runtime| {
                            runtime.block_on(async {
                                let color = ashpd::desktop::Color::pick()
                                    .send()
                                    .await
                                    .ok()?
                                    .response()
                                    .ok()?;
                                Some((
                                    (color.red().clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (color.green().clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (color.blue().clamp(0.0, 1.0) * 255.0).round() as u8,
                                ))
                            })
                        });
                    let _ = sender.send(picked);
                });
                gtk4::glib::timeout_add_local(
                    std::time::Duration::from_millis(50),
                    move || match receiver.try_recv() {
                        Ok(Some(rgb)) => {
                            set_color(rgb);
                            notify();
                            gtk4::glib::ControlFlow::Break
                        }
                        Ok(None) => gtk4::glib::ControlFlow::Break,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            gtk4::glib::ControlFlow::Continue
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            gtk4::glib::ControlFlow::Break
                        }
                    },
                );
            })
        };
        let picker = build_color_picker(get_color, set_color, notify, eyedrop);
        *repaint.borrow_mut() = Some(Rc::downgrade(&picker.repaint));
        let popover = build_color_popover(&picker);
        popover.set_position(gtk4::PositionType::Left);
        popover.set_valign(Align::Start);
        popover.set_parent(&row);
        popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(0, 0, 1, 28)));
        row.connect_destroy({
            let popover = popover.downgrade();
            move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.unparent();
                }
            }
        });
        edit.connect_clicked(move |_| popover.popup());
        Self {
            row,
            trigger,
            swatch,
            value,
            picker,
            changed,
        }
    }

    pub(super) fn widget(&self) -> GtkBox {
        self.row.clone()
    }

    pub(super) fn trigger_button(&self) -> Button {
        self.trigger.clone()
    }

    pub(super) fn set_color(&self, color: [f64; 4]) {
        let rgb = super::widgets::motion_rgb888(super::widgets::motion_rgba(color));
        if self.value.replace(rgb) != rgb {
            self.swatch.queue_draw();
            (self.picker.repaint)();
        }
    }

    pub(super) fn connect_changed(&self, callback: impl Fn((u8, u8, u8)) + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(callback));
    }
}

fn build_color_picker(
    get: Rc<dyn Fn() -> (u8, u8, u8)>,
    set: Rc<dyn Fn((u8, u8, u8))>,
    notify: Rc<dyn Fn()>,
    eyedrop: Rc<dyn Fn()>,
) -> ColorPicker {
    build_compact_color_picker(get, set, notify, eyedrop)
}

fn build_color_popover(picker: &ColorPicker) -> Popover {
    let popover = Popover::new();
    popover.add_css_class("recording-editor-custom-popover");
    popover.add_css_class("editor-text-color-popover");
    popover.set_has_arrow(false);
    let body = GtkBox::new(Orientation::Vertical, 0);
    body.add_css_class("recording-editor-custom-body");
    body.add_css_class("recording-editor-custom-fill");
    body.append(&picker.widget);
    popover.set_child(Some(&body));
    let repaint = picker.repaint.clone();
    popover.connect_show(move |_| repaint());
    popover
}

pub(super) fn sync_text_color_selection(
    swatches: &[([f64; 3], Button)],
    custom: &Button,
    color: [f64; 4],
) {
    let target = super::widgets::motion_rgb888(super::widgets::motion_rgba(color));
    let mut matched = false;
    for (rgb, button) in swatches {
        let candidate = (
            (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        if candidate == target {
            button.add_css_class("selected");
            matched = true;
        } else {
            button.remove_css_class("selected");
        }
    }
    if matched {
        custom.remove_css_class("selected");
    } else {
        custom.add_css_class("selected");
    }
}

#[cfg(test)]
mod tests {
    use super::font_matches_query;

    #[test]
    fn font_search_matches_case_insensitive_name_fragments() {
        assert!(font_matches_query("DejaVu Sans Mono", "MONO"));
        assert!(font_matches_query("DejaVu Sans Mono", "  dej mono  "));
        assert!(font_matches_query("École Sans", "éCOLE"));
        assert!(font_matches_query("Inter", ""));
        assert!(!font_matches_query("Inter", "mono"));
    }

    #[test]
    fn font_and_color_controls_reuse_the_existing_popover_components() {
        let source = include_str!("typography.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        assert!(production.contains("popover.add_css_class(\"editor-popover\")"));
        assert!(production.contains("editor-popover-list-item"));
        assert!(production.contains("SearchEntry::new()"));
        assert!(production.contains("connect_search_changed"));
        assert!(production.contains("No fonts found"));
        assert!(production.contains("build_color_picker("));
        assert!(production.contains("recording-editor-bg-custom-row"));
        assert!(production.contains("recording-editor-bg-custom-edit"));
        assert!(production.contains("build_color_popover("));
        assert!(!production.contains("ColorDialog"));
        assert!(!production.contains("DropDown::"));
    }
}
