//! The frame chip in the stage bar and the frame picker popover it opens.
//!
//! The picker mirrors the still editor's frame picker: W/H fields for a
//! custom size, a three-column grid of ratio tiles drawn as shapes, and the
//! social frame sizes below. Selection paints on the diagram itself, and
//! clicking the active tile returns the canvas to the original source size.

use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use crate::i18n::t;
use crate::recording::editor::model::{DimensionPreset, VideoEditState, FRAME_ASPECT_RATIOS};
use gtk4::cairo::Context;
use gtk4::{
    glib, prelude::*, Align, Box as GtkBox, Button, DrawingArea, Entry, EventControllerFocus, Grid,
    Label, Orientation, PolicyType, Popover, ScrolledWindow, Separator,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// Ratio tiles in the order the still editor's picker shows them. Every label
/// maps to a dimension pair in `FRAME_ASPECT_RATIOS`, which is the model's one
/// source for the generic frame sizes. 21:9 is kept after the standard grid
/// so the video editor's ultrawide option remains reachable.
pub(in crate::recording::editor) const PICKER_RATIO_ORDER: [&str; 10] = [
    "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "21:9",
];

#[derive(Debug, Clone, Copy)]
pub(in crate::recording::editor) struct SocialFrame {
    pub(in crate::recording::editor) key: &'static str,
    pub(in crate::recording::editor) name: &'static str,
    pub(in crate::recording::editor) ratio: &'static str,
    pub(in crate::recording::editor) width: u32,
    pub(in crate::recording::editor) height: u32,
}

const INSTAGRAM_FRAMES: [SocialFrame; 3] = [
    SocialFrame {
        key: "Instagram Post",
        name: "Post",
        ratio: "1:1",
        width: 1080,
        height: 1080,
    },
    SocialFrame {
        key: "Instagram Portrait",
        name: "Portrait",
        ratio: "4:5",
        width: 1080,
        height: 1350,
    },
    SocialFrame {
        key: "Instagram Story",
        name: "Story",
        ratio: "9:16",
        width: 1080,
        height: 1920,
    },
];

const TWITTER_FRAMES: [SocialFrame; 2] = [
    SocialFrame {
        key: "Twitter Tweet",
        name: "Tweet",
        ratio: "16:9",
        width: 1200,
        height: 676,
    },
    SocialFrame {
        key: "Twitter Cover",
        name: "Cover",
        ratio: "3:1",
        width: 1500,
        height: 500,
    },
];

const YOUTUBE_FRAMES: [SocialFrame; 3] = [
    SocialFrame {
        key: "YouTube Banner",
        name: "Banner",
        ratio: "16:9",
        width: 2560,
        height: 1440,
    },
    SocialFrame {
        key: "YouTube Thumbnail",
        name: "Thumbnail",
        ratio: "16:9",
        width: 1280,
        height: 720,
    },
    SocialFrame {
        key: "YouTube Video",
        name: "Video",
        ratio: "16:9",
        width: 1920,
        height: 1080,
    },
];

const PINTEREST_FRAMES: [SocialFrame; 3] = [
    SocialFrame {
        key: "Pinterest Long",
        name: "Long",
        ratio: "10:21",
        width: 1000,
        height: 2100,
    },
    SocialFrame {
        key: "Pinterest Optimal",
        name: "Optimal",
        ratio: "2:3",
        width: 1000,
        height: 1500,
    },
    SocialFrame {
        key: "Pinterest Square",
        name: "Square",
        ratio: "1:1",
        width: 1000,
        height: 1000,
    },
];

pub(in crate::recording::editor) const SOCIAL_GROUPS: [(&str, &[SocialFrame]); 4] = [
    ("Instagram", &INSTAGRAM_FRAMES),
    ("Twitter", &TWITTER_FRAMES),
    ("YouTube", &YOUTUBE_FRAMES),
    ("Pinterest", &PINTEREST_FRAMES),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameSelection {
    Ratio(&'static str),
    Social(&'static str),
    Custom(u32, u32),
}

#[derive(Clone)]
struct FrameTile {
    choice: FrameSelection,
    width: u32,
    height: u32,
    selected: Rc<Cell<bool>>,
    shape: DrawingArea,
    button: Button,
}

pub(in crate::recording::editor) fn ratio_size(label: &str) -> Option<(u32, u32)> {
    FRAME_ASPECT_RATIOS
        .iter()
        .find(|(candidate, _, _)| *candidate == label)
        .map(|(_, width, height)| (*width, *height))
}

fn social_frame(key: &str) -> Option<SocialFrame> {
    SOCIAL_GROUPS
        .iter()
        .flat_map(|(_, frames)| frames.iter())
        .find(|frame| frame.key == key)
        .copied()
}

fn selection_matches_state(selection: FrameSelection, state: &VideoEditState) -> bool {
    if state.dimension_preset == DimensionPreset::Original {
        return false;
    }
    let (width, height) = state.canvas_dimensions();
    match selection {
        FrameSelection::Ratio(label) => ratio_size(label) == Some((width, height)),
        FrameSelection::Social(key) => {
            social_frame(key).is_some_and(|frame| (frame.width, frame.height) == (width, height))
        }
        FrameSelection::Custom(stored_w, stored_h) => (stored_w, stored_h) == (width, height),
    }
}

fn resolve_active(
    state: &VideoEditState,
    selection: &RefCell<Option<FrameSelection>>,
) -> Option<FrameSelection> {
    if state.dimension_preset == DimensionPreset::Original {
        selection.replace(None);
        return None;
    }
    let explicit = *selection.borrow();
    if let Some(choice) = explicit {
        if selection_matches_state(choice, state) {
            return Some(choice);
        }
        selection.replace(None);
    }
    let dimensions = state.canvas_dimensions();
    for &label in &PICKER_RATIO_ORDER {
        if ratio_size(label) == Some(dimensions) {
            return Some(FrameSelection::Ratio(label));
        }
    }
    for &(_, frames) in &SOCIAL_GROUPS {
        for frame in frames {
            if (frame.width, frame.height) == dimensions {
                return Some(FrameSelection::Social(frame.key));
            }
        }
    }
    None
}

fn ratio_shape(
    aspect: f64,
    selected: Rc<Cell<bool>>,
    light: bool,
    scale: f64,
) -> (DrawingArea, Rc<Cell<bool>>) {
    const MAX_W: f64 = 44.0;
    const MAX_H: f64 = 46.0;
    let corner_radius = 3.5 * scale;
    let (shape_w, shape_h) = if aspect >= 1.0 {
        let width = MAX_W * scale;
        (width, (width / aspect).max(10.0))
    } else {
        let height = MAX_H * scale;
        ((height * aspect).max(10.0), height)
    };
    let (slot_w, slot_h) = ((MAX_W * scale).ceil(), shape_h.ceil());
    let area = DrawingArea::new();
    area.set_content_width(slot_w as i32);
    area.set_content_height(slot_h as i32);
    area.set_can_target(false);
    area.set_hexpand(false);
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.add_css_class("recording-editor-frame-tile-shape");
    let highlight = Rc::new(Cell::new(false));
    let lit_flag = highlight.clone();
    area.set_draw_func(move |_, cr, widget_width, widget_height| {
        let is_selected = selected.get();
        let is_lit = lit_flag.get();
        let x = ((f64::from(widget_width) - shape_w) / 2.0).round() + 0.5;
        let y = ((f64::from(widget_height) - shape_h) / 2.0).round() + 0.5;
        let (width, height) = (shape_w.round() - 1.0, shape_h.round() - 1.0);
        let radius = corner_radius.min(width.min(height) * 0.14);
        let outline = |cr: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64| {
            cr.new_sub_path();
            for (cx, cy, start) in [
                (x + width - radius, y + radius, -FRAC_PI_2),
                (x + width - radius, y + height - radius, 0.0),
                (x + radius, y + height - radius, FRAC_PI_2),
                (x + radius, y + radius, PI),
            ] {
                cr.arc(cx, cy, radius, start, start + FRAC_PI_2);
            }
            cr.close_path();
        };
        let tone = if light { 0.07 } else { 1.0 };
        let fill = match (is_selected, is_lit) {
            (true, true) => 0.12,
            (true, false) => 0.11,
            (false, true) => 0.13,
            (false, false) => 0.06,
        };
        let edge = if is_lit {
            0.30
        } else if light {
            0.12
        } else {
            0.10
        };
        outline(cr, x, y, width, height, radius);
        cr.set_source_rgba(tone, tone, tone, fill);
        cr.fill_preserve().ok();
        cr.set_source_rgba(tone, tone, tone, edge);
        cr.set_line_width(ui_px_f(1.0));
        cr.stroke().ok();
        if is_selected {
            cr.set_source_rgb(1.0, 0.404, 0.051);
            cr.set_line_width(ui_px_f(2.0));
            outline(
                cr,
                x + 0.5,
                y + 0.5,
                width - 1.0,
                height - 1.0,
                (radius - 0.5).max(0.0),
            );
            cr.stroke().ok();
        }
    });
    (area, highlight)
}

fn frame_grid() -> Grid {
    let grid = Grid::new();
    grid.add_css_class("recording-editor-frame-grid");
    grid.set_column_homogeneous(true);
    grid.set_row_homogeneous(false);
    grid.set_column_spacing(6);
    grid.set_row_spacing(8);
    grid.set_hexpand(false);
    grid.set_halign(Align::Fill);
    grid
}

fn frame_separator() -> Separator {
    let separator = Separator::new(Orientation::Horizontal);
    separator.add_css_class("recording-editor-frame-separator");
    separator.set_hexpand(false);
    separator.set_halign(Align::Fill);
    separator
}

fn build_tile(
    choice: FrameSelection,
    width: u32,
    height: u32,
    line1: String,
    line2: Option<String>,
    tooltip: String,
    light: bool,
) -> FrameTile {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("recording-editor-frame-tile");
    button.set_tooltip_text(Some(&tooltip));
    button.update_property(&[gtk4::accessible::Property::Label(&tooltip)]);
    button.set_hexpand(false);
    button.set_halign(Align::Center);
    button.set_valign(Align::End);

    let cell = GtkBox::new(Orientation::Vertical, 4);
    cell.set_hexpand(false);
    cell.set_halign(Align::Center);
    cell.add_css_class("recording-editor-frame-tile-cell");
    let selected: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let aspect = width.max(1) as f64 / height.max(1) as f64;
    let (shape, highlight) = ratio_shape(aspect, selected.clone(), light, 1.75);
    {
        let shape = shape.clone();
        button.connect_state_flags_changed(move |button, _| {
            let flags = button.state_flags();
            let lit = flags.contains(gtk4::StateFlags::PRELIGHT)
                || flags.contains(gtk4::StateFlags::FOCUS_VISIBLE);
            if highlight.replace(lit) != lit {
                shape.queue_draw();
            }
        });
    }
    cell.append(&shape);

    let top = Label::new(Some(&line1));
    top.add_css_class("recording-editor-frame-tile-label");
    top.set_xalign(0.5);
    top.set_halign(Align::Center);
    top.set_hexpand(false);
    top.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    top.set_max_width_chars(8);
    cell.append(&top);
    if let Some(second) = line2 {
        let bottom = Label::new(Some(&second));
        bottom.add_css_class("recording-editor-frame-tile-sublabel");
        bottom.set_xalign(0.5);
        bottom.set_halign(Align::Center);
        bottom.set_hexpand(false);
        bottom.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        bottom.set_max_width_chars(8);
        cell.append(&bottom);
    }
    button.set_child(Some(&cell));
    FrameTile {
        choice,
        width,
        height,
        selected,
        shape,
        button,
    }
}

/// The frame chip in the stage's floating bar. Opens the frame picker
/// popover above the bar and follows the state's canvas and label.
pub(super) fn build_frame_chip(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) -> Button {
    let light = !crate::capture::editor::ui_support::prefers_dark_glass_theme();
    let initial_dimensions = {
        let guard = state.lock().unwrap();
        guard.output_dimensions()
    };
    let initial_aspect = initial_dimensions.0.max(1) as f64 / initial_dimensions.1.max(1) as f64;
    let selection: Rc<RefCell<Option<FrameSelection>>> = Rc::new(RefCell::new(None));

    let button = Button::new();
    button.set_has_frame(false);
    button.set_focusable(false);
    button.add_css_class("recording-editor-stage-chip");
    button.add_css_class("recording-editor-frame-chip");
    button.set_tooltip_text(Some(&t("Frame size")));

    let chip = GtkBox::new(Orientation::Horizontal, 8);
    chip.set_valign(Align::Center);
    let chip_aspect = Rc::new(Cell::new(initial_aspect));
    let chip_shape = DrawingArea::new();
    chip_shape.set_content_width(ui_px(20.0));
    chip_shape.set_content_height(ui_px(14.0));
    chip_shape.set_valign(Align::Center);
    chip_shape.set_can_target(false);
    chip_shape.set_draw_func({
        let chip_aspect = chip_aspect.clone();
        move |area, cr, width, height| {
            let (width, height) = (f64::from(width), f64::from(height));
            let ratio = chip_aspect.get().clamp(0.4, 2.5);
            let (box_w, box_h) = if ratio >= width / height {
                (width - 2.0, (width - 2.0) / ratio)
            } else {
                ((height - 2.0) * ratio, height - 2.0)
            };
            let (x, y) = ((width - box_w) / 2.0, (height - box_h) / 2.0);
            let radius = 2.5_f64.min(box_w / 2.0).min(box_h / 2.0);
            cr.new_sub_path();
            cr.arc(x + box_w - radius, y + radius, radius, -FRAC_PI_2, 0.0);
            cr.arc(
                x + box_w - radius,
                y + box_h - radius,
                radius,
                0.0,
                FRAC_PI_2,
            );
            cr.arc(x + radius, y + box_h - radius, radius, FRAC_PI_2, PI);
            cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
            cr.close_path();
            let color = area.color();
            cr.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()) * 0.35,
            );
            cr.fill_preserve().ok();
            cr.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()),
            );
            cr.set_line_width(ui_px_f(1.5));
            cr.stroke().ok();
        }
    });
    let chip_label = Label::new(Some(&t("Original")));
    chip_label.add_css_class("recording-editor-stage-chip-label");
    chip.append(&chip_shape);
    chip.append(&chip_label);
    button.set_child(Some(&chip));

    let popover = Popover::new();
    popover.add_css_class("recording-editor-frame-popover");
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Top);
    popover.set_parent(&button);

    let body = GtkBox::new(Orientation::Vertical, 10);
    body.add_css_class("recording-editor-frame-popover-body");
    body.set_focusable(true);
    let frame_section = GtkBox::new(Orientation::Vertical, 8);
    frame_section.set_hexpand(false);
    frame_section.set_halign(Align::Fill);

    let w_entry = Entry::new();
    w_entry.set_text(&initial_dimensions.0.to_string());
    w_entry.set_width_chars(4);
    w_entry.set_max_width_chars(4);
    w_entry.set_hexpand(true);
    w_entry.set_halign(Align::Fill);
    w_entry.add_css_class("recording-editor-frame-dim-entry");
    w_entry.set_tooltip_text(Some(&t("Frame width in pixels")));
    let h_entry = Entry::new();
    h_entry.set_text(&initial_dimensions.1.to_string());
    h_entry.set_width_chars(4);
    h_entry.set_max_width_chars(4);
    h_entry.set_hexpand(true);
    h_entry.set_halign(Align::Fill);
    h_entry.add_css_class("recording-editor-frame-dim-entry");
    h_entry.set_tooltip_text(Some(&t("Frame height in pixels")));

    let dim_row = GtkBox::new(Orientation::Horizontal, 6);
    dim_row.add_css_class("recording-editor-frame-dim-row");
    dim_row.set_hexpand(false);
    dim_row.set_halign(Align::Fill);
    let w_pill = GtkBox::new(Orientation::Horizontal, 6);
    w_pill.add_css_class("recording-editor-frame-dim-pill");
    w_pill.set_hexpand(true);
    w_pill.set_halign(Align::Fill);
    let w_unit = Label::new(Some(&t("W")));
    w_unit.add_css_class("recording-editor-frame-dim-unit");
    w_unit.set_hexpand(false);
    w_pill.append(&w_unit);
    w_pill.append(&w_entry);
    let h_pill = GtkBox::new(Orientation::Horizontal, 6);
    h_pill.add_css_class("recording-editor-frame-dim-pill");
    h_pill.set_hexpand(true);
    h_pill.set_halign(Align::Fill);
    let h_unit = Label::new(Some(&t("H")));
    h_unit.add_css_class("recording-editor-frame-dim-unit");
    h_unit.set_hexpand(false);
    h_pill.append(&h_unit);
    h_pill.append(&h_entry);
    dim_row.append(&w_pill);
    dim_row.append(&h_pill);

    let frame_error = Label::new(None);
    frame_error.add_css_class("recording-editor-frame-error");
    frame_error.set_wrap(true);
    frame_error.set_xalign(0.0);
    frame_error.set_halign(Align::Fill);
    frame_error.set_hexpand(false);
    frame_error.set_visible(false);

    let mut tiles: Vec<FrameTile> = Vec::new();
    let frame_expanded = GtkBox::new(Orientation::Vertical, 10);
    frame_expanded.add_css_class("recording-editor-frame-expanded");
    frame_expanded.set_hexpand(false);
    frame_expanded.set_halign(Align::Fill);

    let generic_grid = frame_grid();
    for (index, label) in PICKER_RATIO_ORDER.into_iter().enumerate() {
        let Some((width, height)) = ratio_size(label) else {
            continue;
        };
        let tooltip = format!("{} · {label}", t("Frame"));
        let tile = build_tile(
            FrameSelection::Ratio(label),
            width,
            height,
            t(label),
            None,
            tooltip,
            light,
        );
        generic_grid.attach(&tile.button, (index % 3) as i32, (index / 3) as i32, 1, 1);
        tiles.push(tile);
    }
    frame_expanded.append(&generic_grid);

    for (group_name, frames) in SOCIAL_GROUPS {
        frame_expanded.append(&frame_separator());
        let header = Label::new(Some(&t(group_name)));
        header.add_css_class("recording-editor-frame-subheader");
        header.set_xalign(0.0);
        header.set_halign(Align::Fill);
        header.set_hexpand(false);
        header.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        frame_expanded.append(&header);
        let grid = frame_grid();
        for (index, frame) in frames.iter().enumerate() {
            let tile = build_tile(
                FrameSelection::Social(frame.key),
                frame.width,
                frame.height,
                t(frame.name),
                Some(frame.ratio.to_string()),
                format!(
                    "{} · {} · {}×{}",
                    t(group_name),
                    t(frame.name),
                    frame.width,
                    frame.height
                ),
                light,
            );
            grid.attach(&tile.button, index as i32, 0, 1, 1);
            tiles.push(tile);
        }
        frame_expanded.append(&grid);
    }

    frame_section.append(&dim_row);
    frame_section.append(&frame_error);
    frame_section.append(&frame_expanded);
    body.append(&frame_section);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(540)
        .min_content_width(320)
        .build();
    scroll.add_css_class("recording-editor-frame-popover-scroll");
    scroll.set_child(Some(&body));
    popover.set_child(Some(&scroll));

    let tiles = Rc::new(tiles);
    let previous_key: RefCell<Option<(Option<FrameSelection>, String, u32, u32)>> =
        RefCell::new(None);
    let sync: Rc<dyn Fn()> = {
        let state = state.clone();
        let selection = selection.clone();
        let chip_label = chip_label.clone();
        let chip_shape = chip_shape.clone();
        let chip_aspect = chip_aspect.clone();
        let tiles = tiles.clone();
        let w_entry = w_entry.clone();
        let h_entry = h_entry.clone();
        Rc::new(move || {
            let (active, label_text, out_w, out_h) = {
                let guard = state.lock().unwrap();
                let active = resolve_active(&guard, &selection);
                let original = guard.dimension_preset == DimensionPreset::Original;
                let (out_w, out_h) = guard.output_dimensions();
                let label_text = if original {
                    t("Original")
                } else {
                    match active {
                        Some(FrameSelection::Ratio(label)) => label.to_string(),
                        Some(FrameSelection::Social(key)) => social_frame(key)
                            .map(|frame| frame.ratio.to_string())
                            .unwrap_or_else(|| guard.canvas_label().to_string()),
                        Some(FrameSelection::Custom(width, height)) => {
                            format!("{width}\u{00d7}{height}")
                        }
                        None => guard.canvas_label().to_string(),
                    }
                };
                (active, label_text, out_w.max(1), out_h.max(1))
            };
            for tile in tiles.iter() {
                let selected = active == Some(tile.choice);
                if tile.selected.replace(selected) != selected {
                    tile.shape.queue_draw();
                }
            }
            let key = (active, label_text.clone(), out_w, out_h);
            if previous_key.replace(Some(key.clone())) == Some(key) {
                return;
            }
            chip_label.set_text(&label_text);
            chip_aspect.set(out_w as f64 / out_h as f64);
            chip_shape.queue_draw();
            if !w_entry
                .state_flags()
                .contains(gtk4::StateFlags::FOCUS_WITHIN)
                && !h_entry
                    .state_flags()
                    .contains(gtk4::StateFlags::FOCUS_WITHIN)
            {
                let width_text = out_w.to_string();
                let height_text = out_h.to_string();
                if w_entry.text().as_str() != width_text {
                    w_entry.set_text(&width_text);
                }
                if h_entry.text().as_str() != height_text {
                    h_entry.set_text(&height_text);
                }
            }
        })
    };

    for tile in tiles.iter() {
        let state = state.clone();
        let selection = selection.clone();
        let sync = sync.clone();
        let on_change = on_change.clone();
        let frame_error = frame_error.clone();
        let choice = tile.choice;
        let width = tile.width;
        let height = tile.height;
        tile.button.connect_clicked(move |_| {
            {
                let mut guard = state.lock().unwrap();
                let active = resolve_active(&guard, &selection);
                if active == Some(choice) {
                    guard.reset_aspect_ratio();
                    selection.replace(None);
                } else {
                    guard.apply_aspect_ratio(width, height);
                    selection.replace(Some(choice));
                }
            }
            frame_error.set_visible(false);
            sync();
            on_change();
        });
    }

    let apply_custom: Rc<dyn Fn()> = {
        let state = state.clone();
        let selection = selection.clone();
        let w_entry = w_entry.clone();
        let h_entry = h_entry.clone();
        let frame_error = frame_error.clone();
        let sync = sync.clone();
        let on_change = on_change.clone();
        Rc::new(move || {
            fn parse_dim(text: &str) -> Option<u32> {
                text.trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (16..=7680).contains(value))
            }
            let (Some(width), Some(height)) = (
                parse_dim(w_entry.text().as_str()),
                parse_dim(h_entry.text().as_str()),
            ) else {
                frame_error.set_text(&t(
                    "That size was not applied. Width and height must be between 16 and 7680 pixels.",
                ));
                frame_error.set_visible(true);
                return;
            };
            let current = state.lock().unwrap().output_dimensions();
            if (width, height) == current {
                frame_error.set_visible(false);
                return;
            }
            let actual = {
                let mut guard = state.lock().unwrap();
                guard.apply_aspect_ratio(width, height);
                let actual = guard.output_dimensions();
                selection.replace(Some(FrameSelection::Custom(actual.0, actual.1)));
                actual
            };
            frame_error.set_visible(false);
            let width_text = actual.0.to_string();
            let height_text = actual.1.to_string();
            if w_entry.text().as_str() != width_text {
                w_entry.set_text(&width_text);
            }
            if h_entry.text().as_str() != height_text {
                h_entry.set_text(&height_text);
            }
            sync();
            on_change();
        })
    };
    {
        let apply_custom = apply_custom.clone();
        w_entry.connect_activate(move |_| apply_custom());
    }
    {
        let apply_custom = apply_custom.clone();
        h_entry.connect_activate(move |_| apply_custom());
    }
    {
        let focus = EventControllerFocus::new();
        let apply_custom = apply_custom.clone();
        focus.connect_leave(move |_| apply_custom());
        w_entry.add_controller(focus);
    }
    {
        let focus = EventControllerFocus::new();
        let apply_custom = apply_custom.clone();
        focus.connect_leave(move |_| apply_custom());
        h_entry.add_controller(focus);
    }

    button.connect_clicked({
        let popover = popover.clone();
        let scroll = scroll.clone();
        let body = body.clone();
        let sync = sync.clone();
        let frame_error = frame_error.clone();
        move |button| {
            frame_error.set_visible(false);
            sync();
            if let Some(window) = button
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok())
            {
                let window_width = window.width().max(1) as f32;
                let window_height = window.height().max(1) as f32;
                let bar_bounds = button
                    .parent()
                    .and_then(|bar| bar.compute_bounds(&window))
                    .or_else(|| button.compute_bounds(&window));
                let (bar_top, bar_bottom) = bar_bounds
                    .map(|bounds| (bounds.y(), bounds.y() + bounds.height()))
                    .unwrap_or((window_height * 0.7, window_height * 0.7));
                let margin = 12.0_f32;
                let space_above = (bar_top - margin).max(0.0);
                let space_below = (window_height - bar_bottom - margin).max(0.0);
                let open_upward = space_above >= space_below;
                popover.set_position(if open_upward {
                    gtk4::PositionType::Top
                } else {
                    gtk4::PositionType::Bottom
                });
                // Keep the picker inside the editor window: the popover draws
                // its own border and padding outside the scroll area, so leave
                // room for the chrome and a small gap under the window edge.
                let room = if open_upward {
                    space_above
                } else {
                    space_below
                };
                let max_height = (room - 34.0).clamp(48.0, 540.0);
                scroll.set_max_content_height(max_height as i32);
                let max_width = (window_width - 36.0).max(240.0);
                let width = 320.0_f32.min(max_width);
                scroll.set_min_content_width(width as i32);
                scroll.set_max_content_width(width as i32);
                scroll.queue_resize();
            }
            if let Some(bounds) = button.parent().and_then(|bar| bar.compute_bounds(button)) {
                popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round() as i32,
                    bounds.height().round() as i32,
                )));
            }
            popover.popup();
            // A popover focuses its first field on open; keep focus on the
            // picker itself so the W/H fields are not being typed into.
            let body = body.clone();
            glib::idle_add_local_once(move || {
                body.grab_focus();
            });
        }
    });

    button.add_tick_callback({
        let sync = sync.clone();
        move |_, _| {
            sync();
            glib::ControlFlow::Continue
        }
    });
    sync();
    button
}
