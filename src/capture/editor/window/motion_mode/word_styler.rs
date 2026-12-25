//! Word chips above Motion's typography tools.
//!
//! A single-word title has nothing to split, so the panel stays hidden and
//! the sidebar edits the whole title as before. With more words the chips let
//! the user style every word at once ("Styling All") or pick individual words
//! and override only those.

use crate::capture::editor::ui_support::ui_px;
use gtk4::{prelude::*, Align, Box as GtkBox, Button, FlowBox, Label, Orientation};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::capture::editor::window::icon_names;
use crate::i18n::{t, tfmt};
use crate::recording::editor::model::motion_text_word_spans;

type SelectionChanged = Rc<RefCell<Option<Rc<dyn Fn(Option<usize>)>>>>;

#[derive(Clone)]
pub(in crate::capture::editor::window) struct MotionWordStyler {
    root: GtkBox,
    heading: Label,
    clear: Button,
    flow: FlowBox,
    chips: Rc<RefCell<Vec<Button>>>,
    selection: Rc<RefCell<Vec<usize>>>,
    segment: Rc<Cell<Option<usize>>>,
    words: Rc<RefCell<Vec<String>>>,
    changed: SelectionChanged,
}

impl MotionWordStyler {
    pub(super) fn new() -> Self {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.add_css_class("editor-text-word-styler");
        root.set_visible(false);

        let header = GtkBox::new(Orientation::Horizontal, 6);
        header.set_hexpand(true);
        let heading = Label::new(Some(&t("Styling All")));
        heading.add_css_class("editor-text-word-heading");
        heading.set_xalign(0.0);
        heading.set_hexpand(true);
        let clear = Button::new();
        clear.add_css_class("editor-text-word-clear");
        clear.set_has_frame(false);
        clear.set_valign(Align::Center);
        let clear_icon = gtk4::Image::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
        clear_icon.set_pixel_size(ui_px(15.0));
        clear.set_child(Some(&clear_icon));
        clear.set_tooltip_text(Some(&t("Clear word styling")));
        clear.update_property(&[gtk4::accessible::Property::Label(&t("Clear word styling"))]);
        clear.set_visible(false);
        header.append(&heading);
        header.append(&clear);
        root.append(&header);

        let flow = FlowBox::new();
        flow.add_css_class("editor-text-word-flow");
        flow.set_selection_mode(gtk4::SelectionMode::None);
        flow.set_homogeneous(false);
        flow.set_min_children_per_line(1);
        flow.set_max_children_per_line(16);
        flow.set_column_spacing(6);
        flow.set_row_spacing(6);
        flow.set_valign(Align::Start);
        flow.set_halign(Align::Fill);
        flow.set_hexpand(true);
        root.append(&flow);

        let chips = Rc::new(RefCell::new(Vec::new()));
        let selection = Rc::new(RefCell::new(Vec::new()));
        let segment = Rc::new(Cell::new(None));
        let words = Rc::new(RefCell::new(Vec::new()));
        let changed: SelectionChanged = Rc::new(RefCell::new(None));

        Self {
            root,
            heading,
            clear,
            flow,
            chips,
            selection,
            segment,
            words,
            changed,
        }
    }

    pub(super) fn widget(&self) -> GtkBox {
        self.root.clone()
    }

    pub(super) fn clear_button(&self) -> Button {
        self.clear.clone()
    }

    pub(super) fn clear_selection(&self) {
        if self.selection.borrow().is_empty() {
            return;
        }
        self.selection.borrow_mut().clear();
        sync_word_panel_ui(&self.heading, &self.clear, &self.chips.borrow(), &[]);
        if let Some(callback) = self.changed.borrow().as_ref() {
            callback(self.segment.get());
        }
    }

    pub(super) fn selection(&self) -> Rc<RefCell<Vec<usize>>> {
        self.selection.clone()
    }

    pub(super) fn selected_words(&self) -> Vec<usize> {
        self.selection.borrow().clone()
    }

    pub(super) fn connect_changed(&self, callback: impl Fn(Option<usize>) + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(callback));
    }

    /// Update the chips for the displayed title. Switching clips clears the
    /// selection; editing text keeps valid word indexes selected.
    pub(super) fn sync(&self, segment: Option<usize>, text: &str) {
        let spans = motion_text_word_spans(text);
        let labels: Vec<String> = spans
            .iter()
            .map(|&(start, end)| text[start..end].to_string())
            .collect();
        let words_changed = *self.words.borrow() != labels;
        if words_changed {
            self.rebuild_chips(&labels);
            self.words.replace(labels);
        }
        let segment_changed = self.segment.replace(segment) != segment;
        if segment_changed {
            self.selection.borrow_mut().clear();
        }
        if spans.len() <= 1 {
            self.root.set_visible(false);
            self.selection.borrow_mut().clear();
            sync_word_panel_ui(&self.heading, &self.clear, &self.chips.borrow(), &[]);
            return;
        }
        let count = spans.len();
        self.selection.borrow_mut().retain(|word| *word < count);
        self.root.set_visible(true);
        sync_word_panel_ui(
            &self.heading,
            &self.clear,
            &self.chips.borrow(),
            &self.selection.borrow(),
        );
    }

    fn rebuild_chips(&self, words: &[String]) {
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
        }
        let mut chips = self.chips.borrow_mut();
        chips.clear();
        for (index, word) in words.iter().enumerate() {
            let label = Label::new(Some(word));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(18);
            let button = Button::new();
            button.set_has_frame(false);
            button.add_css_class("editor-word-chip");
            button.set_child(Some(&label));
            button.set_tooltip_text(Some(word));
            button.update_property(&[gtk4::accessible::Property::Label(word)]);
            button.connect_clicked({
                let selection = self.selection.clone();
                let chips = self.chips.clone();
                let heading = self.heading.clone();
                let clear = self.clear.clone();
                let changed = self.changed.clone();
                let segment = self.segment.clone();
                move |_| {
                    {
                        let mut selected = selection.borrow_mut();
                        if let Some(position) = selected.iter().position(|word| *word == index) {
                            selected.remove(position);
                        } else {
                            selected.push(index);
                            selected.sort_unstable();
                        }
                    }
                    sync_word_panel_ui(&heading, &clear, &chips.borrow(), &selection.borrow());
                    if let Some(callback) = changed.borrow().as_ref() {
                        callback(segment.get());
                    }
                }
            });
            self.flow.append(&button);
            chips.push(button);
        }
    }
}

fn sync_word_panel_ui(heading: &Label, clear: &Button, chips: &[Button], selection: &[usize]) {
    if selection.is_empty() {
        heading.set_text(&t("Styling All"));
        clear.set_visible(false);
    } else if selection.len() == 1 {
        heading.set_text(&tfmt("Styling {count} Item", &[("count", "1")]));
        clear.set_visible(true);
    } else {
        let count = selection.len().to_string();
        heading.set_text(&tfmt("Styling {count} Items", &[("count", &count)]));
        clear.set_visible(true);
    }
    for (index, chip) in chips.iter().enumerate() {
        if selection.contains(&index) {
            chip.add_css_class("selected");
        } else {
            chip.remove_css_class("selected");
        }
    }
}
