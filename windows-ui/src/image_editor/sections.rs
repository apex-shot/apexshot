//! The Linux Appearance panel's tool groups below its Background card.
//!
//! After the fill-source card, the builder stacks Border, Shadow, Style and
//! Frame in a fixed order. These groups drive the static document.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::cairo::Context as CairoContext;
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, GestureClick, GestureDrag, Grid, Image,
    Label, Orientation, PolicyType, Popover, Revealer, RevealerTransitionType, ScrolledWindow,
    Stack, ToggleButton,
};

use super::annotate::EditorHost;
use super::ui_support::px;
use crate::capture::editor::state::background::{Fill, FrameRatio, Layout};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::style_render::needs_backdrop;
use crate::capture::editor::types::FrameStyle;
use crate::capture::editor::upscale::SourceUpscale;
use crate::capture::editor::window::icon_names;
use crate::i18n::{t, tfmt};
use crate::recording::editor::model::{MotionSceneShadow, MotionSceneShadowPreset};
use crate::video_editor::side_panel::FilledSlider;

/// Edge of one wallpaper thumbnail. The tile is pinned to it and centred in
/// its grid cell, exactly as the Linux panel pins its tiles: a homogeneous
/// column otherwise stretches the preview and the grid stops reading as a
/// catalog.
const TILE_EDGE: f64 = 56.0;
/// Height of the catalog's own viewport. The grid scrolls inside it, so the
/// shared Padding and Radius rows below stay in reach.
const CATALOG_HEIGHT: f64 = 260.0;
const GRID_GAP: f64 = 8.0;
const WALLPAPER_COLUMNS: usize = 4;
const TILE_RADIUS: f64 = 11.0;

/// One card in the inspector: a heading over the rows it owns, the same
/// raised surface the Linux sidebar gives every tool group.
pub(super) fn section_card(title: &str, scale: f64) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    section.add_css_class("image-editor-section");
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("image-editor-section-title");
    heading.set_xalign(0.0);
    section.append(&heading);
    section
}

/// A hint line under the rows it explains, the Linux editor's quiet copy.
fn hint(text: &str) -> Label {
    let label = Label::new(Some(&t(text)));
    label.add_css_class("image-editor-hint");
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

/// The quiet tier marker on a Studio group's header. The controls stay
/// usable; the badge only says which tier owns them, so it hides once Studio
/// is unlocked. Activation can happen while the editor is open, so the check
/// runs again whenever the header is shown.
fn studio_badge(header: &GtkBox) -> Label {
    let badge = Label::new(Some(&t("Studio")));
    badge.add_css_class("image-editor-studio-badge");
    badge.set_valign(Align::Center);
    badge.set_tooltip_text(Some(&t("Included with Studio")));
    badge.set_visible(!crate::studio_entitlement::studio_unlocked());
    header.connect_map({
        let badge = badge.downgrade();
        move |_| {
            if let Some(badge) = badge.upgrade() {
                badge.set_visible(!crate::studio_entitlement::studio_unlocked());
            }
        }
    });
    badge
}

fn disclosure_row(title: &str, body: &GtkBox, scale: f64, reveal: Option<&RevealAction>) -> GtkBox {
    disclosure_row_with_badge(title, body, scale, false, reveal)
}

/// A tool group below the fill tabs: a clickable header row (title and
/// chevron) over a revealer, collapsed by default. The fill tabs own the top
/// of the panel; everything else opens on demand, so the sidebar never
/// becomes one long scroll.
pub(super) fn disclosure_row_with_badge(
    title: &str,
    body: &GtkBox,
    scale: f64,
    studio: bool,
    reveal: Option<&RevealAction>,
) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    card.add_css_class("image-editor-section");

    let header = GtkBox::new(Orientation::Horizontal, px(8.0, scale));
    header.add_css_class("image-editor-disclosure-header");
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("image-editor-section-title");
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    let chevron = Image::from_icon_name("chevron-right-regular");
    chevron.set_pixel_size(px(12.0, scale));
    chevron.set_valign(Align::Center);
    chevron.add_css_class("image-editor-disclosure-chevron");
    header.append(&heading);
    if studio {
        header.append(&studio_badge(&header));
    }
    header.append(&chevron);
    card.append(&header);

    let revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .transition_duration(120)
        .child(body)
        .build();
    revealer.set_hexpand(false);
    revealer.set_halign(Align::Fill);
    revealer.set_reveal_child(false);
    card.append(&revealer);

    let set_open: Rc<dyn Fn(bool)> = Rc::new({
        let revealer = revealer.clone();
        let chevron = chevron.clone();
        move |open: bool| {
            revealer.set_reveal_child(open);
            chevron.set_icon_name(Some(if open {
                "chevron-down-regular"
            } else {
                "chevron-right-regular"
            }));
        }
    });
    if let Some(reveal) = reveal {
        *reveal.borrow_mut() = Some(set_open.clone());
    }
    let click = GestureClick::new();
    click.connect_pressed({
        let revealer = revealer.clone();
        let set_open = set_open.clone();
        move |_, _, _, _| set_open(!revealer.reveals_child())
    });
    header.add_controller(click);
    card
}

/// One tile registered in a selection namespace: its ring flag and the shape
/// that paints it.
type TileEntry = (Rc<Cell<bool>>, DrawingArea);

/// Selection state shared by a grid of tiles: at most one tile carries its
/// ring, and clicking the selected tile hands selection back (reset).
#[derive(Clone)]
struct TileSelection {
    tiles: Rc<RefCell<Vec<TileEntry>>>,
    selected: Rc<Cell<Option<usize>>>,
}

impl TileSelection {
    fn new() -> Self {
        Self {
            tiles: Rc::new(RefCell::new(Vec::new())),
            selected: Rc::new(Cell::new(None)),
        }
    }

    /// Register a tile so clicking elsewhere can un-site its ring.
    fn push(&self, flag: Rc<Cell<bool>>, shape: &DrawingArea) {
        self.tiles.borrow_mut().push((flag, shape.clone()));
    }

    /// Apply the picker's rule to a click on tile `index`: an already
    /// selected tile resets selection, any other takes the ring.
    fn clicked(&self, index: usize, tile_flag: &Rc<Cell<bool>>, _tile: &DrawingArea) {
        let now = if self.selected.get() == Some(index) {
            None
        } else {
            Some(index)
        };
        self.selected.set(now);
        let on = now == Some(index);
        tile_flag.set(on);
        for (flag, shape) in self.tiles.borrow().iter() {
            let is_this = Rc::ptr_eq(flag, tile_flag);
            flag.set(is_this && on);
            shape.queue_draw();
        }
    }

    fn clear(&self) {
        self.selected.set(None);
        for (flag, shape) in self.tiles.borrow().iter() {
            flag.set(false);
            shape.queue_draw();
        }
    }
}

// ── Export quality ──────────────────────────────────────────────────

const MODE_TIPS: [&str; 3] = ["Export at the original size", "Neural 2×", "Neural 4×"];

fn upscale_mode(index: usize) -> SourceUpscale {
    match index {
        0 => SourceUpscale::Off,
        1 => SourceUpscale::Neural2x,
        _ => SourceUpscale::Neural4x,
    }
}

fn upscale_index(mode: SourceUpscale) -> usize {
    match mode {
        SourceUpscale::Off => 0,
        SourceUpscale::Neural2x => 1,
        SourceUpscale::Neural4x => 2,
    }
}

/// Enhance the export pixels in the background so the export that follows
/// a mode pick reuses the result instead of running the network then.
fn prewarm_upscale(host: &EditorHost, mode: SourceUpscale) {
    if mode == SourceUpscale::Off {
        return;
    }
    if let Some((base, actions)) = host.read(|st| st.export_source()) {
        std::thread::spawn(move || {
            let source = EditorState::flatten_effects(&base, &actions);
            let _ = crate::capture::editor::upscale::enhance_cached(&source, mode);
        });
    }
}

/// The Export quality card: Off / 2× / 4× neural enlargement for image
/// exports, the export size it produces, and the free before / after sheet.
pub(super) fn export_quality(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    window: &gtk4::ApplicationWindow,
) -> (GtkBox, Rc<dyn Fn()>) {
    let card = GtkBox::new(Orientation::Vertical, px(10.0, scale));
    card.add_css_class("image-editor-section");
    card.add_css_class("image-editor-upscale-section");

    let header = GtkBox::new(Orientation::Horizontal, px(8.0, scale));
    let title = Label::new(Some(&t("Export quality")));
    title.add_css_class("image-editor-section-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);
    header.append(&studio_badge(&header));
    card.append(&header);

    let tray = GtkBox::new(Orientation::Horizontal, 0);
    tray.add_css_class("image-editor-bg-tabs");
    tray.add_css_class("image-editor-upscale-segmented");
    tray.set_hexpand(true);
    tray.set_homogeneous(true);
    let tabs: Rc<Vec<ToggleButton>> = Rc::new(
        ["Off", "2×", "4×"]
            .iter()
            .map(|label| source_tab(label))
            .collect(),
    );
    for (index, tab) in tabs.iter().enumerate() {
        if index > 0 {
            tab.set_group(Some(&tabs[0]));
        }
        tab.set_tooltip_text(Some(&t(MODE_TIPS[index])));
        tray.append(tab);
    }
    tabs[0].set_active(true);
    card.append(&tray);

    let meta = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    meta.add_css_class("image-editor-upscale-meta");
    let source_size = Label::new(None);
    source_size.add_css_class("image-editor-upscale-size");
    source_size.set_xalign(0.0);
    let arrow = Label::new(Some("→"));
    arrow.add_css_class("image-editor-upscale-arrow");
    arrow.set_xalign(0.0);
    let output_size = Label::new(None);
    output_size.add_css_class("image-editor-upscale-output");
    output_size.set_xalign(0.0);
    meta.append(&source_size);
    meta.append(&arrow);
    meta.append(&output_size);
    card.append(&meta);

    let notice = Label::new(None);
    notice.add_css_class("image-editor-upscale-notice");
    notice.set_wrap(true);
    notice.set_xalign(0.0);
    notice.set_visible(false);
    card.append(&notice);

    // An action row: what it shows, then a chevron for the sheet it opens.
    let compare = Button::new();
    compare.add_css_class("image-editor-upscale-compare");
    compare.set_has_frame(false);
    compare.set_hexpand(true);
    let compare_row = GtkBox::new(Orientation::Horizontal, px(10.0, scale));
    let compare_icon = Image::from_icon_name(icon_names::custom::SQUARE_SPLIT_HORIZONTAL_SYMBOLIC);
    compare_icon.set_pixel_size(px(16.0, scale));
    compare_icon.add_css_class("image-editor-upscale-compare-icon");
    let compare_label = Label::new(Some(&t("Compare before / after")));
    compare_label.add_css_class("image-editor-upscale-compare-label");
    compare_label.set_xalign(0.0);
    compare_label.set_hexpand(true);
    let compare_chevron = Image::from_icon_name(icon_names::shipped::CHEVRON_RIGHT_REGULAR);
    compare_chevron.set_pixel_size(px(12.0, scale));
    compare_chevron.add_css_class("image-editor-upscale-compare-chevron");
    compare_row.append(&compare_icon);
    compare_row.append(&compare_label);
    compare_row.append(&compare_chevron);
    compare.set_child(Some(&compare_row));
    compare.set_tooltip_text(Some(&t(
        "Preview neural enhancement without a Studio license",
    )));
    compare.set_sensitive(false);
    card.append(&compare);

    card.append(&hint("Sharpens small screenshots on this device, up to 1 megapixel. Missing detail cannot always be recovered."));

    let syncing = Rc::new(Cell::new(false));
    for (index, tab) in tabs.iter().enumerate() {
        tab.connect_toggled({
            let syncing = syncing.clone();
            let host = host.cloned();
            move |button| {
                if !button.is_active() || syncing.get() {
                    return;
                }
                let mode = upscale_mode(index);
                if let Some(host) = &host {
                    host.mutate(|st| {
                        if st.source_upscale != mode {
                            st.source_upscale = mode;
                        }
                    });
                    prewarm_upscale(host, mode);
                }
            }
        });
    }

    compare.connect_clicked({
        let host = host.cloned();
        let window = window.downgrade();
        let tabs = tabs.clone();
        move |_| {
            let Some(host) = &host else {
                return;
            };
            let Some(window) = window.upgrade() else {
                return;
            };
            let current = host.read(|st| st.source_upscale).unwrap_or_default();
            let initial = if current == SourceUpscale::Off {
                SourceUpscale::Neural2x
            } else {
                current
            };
            let on_apply: Rc<dyn Fn(SourceUpscale)> = {
                let tabs = tabs.clone();
                Rc::new(move |mode| {
                    if let Some(tab) = tabs.get(upscale_index(mode)) {
                        tab.set_active(true);
                    }
                })
            };
            super::upscale_compare::show(&window, host, scale, initial, on_apply);
        }
    });

    let sync: Rc<dyn Fn()> = {
        let tray = tray.clone();
        let compare = compare.clone();
        let meta = meta.clone();
        let notice = notice.clone();
        let source_size = source_size.clone();
        let arrow = arrow.clone();
        let output_size = output_size.clone();
        let tabs = tabs.clone();
        let syncing = syncing.clone();
        let host = host.cloned();
        Rc::new(move || {
            let info = host.as_ref().and_then(|host| {
                host.read(|st| {
                    (
                        st.source_upscale,
                        st.working_image.dimensions(),
                        st.export_dimensions(SourceUpscale::Off),
                        [
                            st.export_dimensions(SourceUpscale::Neural2x),
                            st.export_dimensions(SourceUpscale::Neural4x),
                        ],
                        [
                            st.upscale_unavailable_reason(SourceUpscale::Neural2x),
                            st.upscale_unavailable_reason(SourceUpscale::Neural4x),
                        ],
                    )
                })
            });
            let Some((mode, (width, height), off, outputs, reasons)) = info else {
                tray.set_sensitive(false);
                compare.set_sensitive(false);
                meta.set_visible(false);
                notice.set_visible(false);
                syncing.set(true);
                tabs[0].set_active(true);
                syncing.set(false);
                return;
            };
            tray.set_sensitive(true);
            for k in 0..2 {
                let reason = &reasons[k];
                tabs[k + 1].set_sensitive(reason.is_none());
                let tip = match reason {
                    Some(reason) => t(reason),
                    None => t(MODE_TIPS[k + 1]),
                };
                tabs[k + 1].set_tooltip_text(Some(&tip));
            }
            compare.set_sensitive(reasons[0].is_none());
            let compare_tip = match &reasons[0] {
                Some(reason) => t(reason),
                None => t("Preview neural enhancement without a Studio license"),
            };
            compare.set_tooltip_text(Some(&compare_tip));

            let mut effective = mode;
            if effective != SourceUpscale::Off && reasons[upscale_index(effective) - 1].is_some() {
                effective = SourceUpscale::Off;
                if let Some(host) = &host {
                    let weak = Rc::downgrade(host);
                    gtk4::glib::idle_add_local_once(move || {
                        if let Some(host) = weak.upgrade() {
                            host.mutate(|st| st.source_upscale = SourceUpscale::Off);
                        }
                    });
                }
            }
            let index = upscale_index(effective);
            if !tabs[index].is_active() {
                syncing.set(true);
                tabs[index].set_active(true);
                syncing.set(false);
            }

            match &reasons[0] {
                Some(reason) => {
                    notice.set_text(&tfmt(
                        "{reason} This image is {width} × {height} pixels. Crop it or choose a smaller image to enable enhancement.",
                        &[
                            ("reason", &t(reason)),
                            ("width", &width.to_string()),
                            ("height", &height.to_string()),
                        ],
                    ));
                    notice.set_visible(true);
                    meta.set_visible(false);
                }
                None => {
                    notice.set_visible(false);
                    meta.set_visible(true);
                }
            }

            if effective == SourceUpscale::Off {
                source_size.set_text(&format!("{} × {} px", off.0, off.1));
                arrow.set_visible(false);
                output_size.set_visible(false);
            } else {
                let output = outputs[index - 1];
                source_size.set_text(&format!("{} × {}", off.0, off.1));
                arrow.set_visible(true);
                output_size.set_visible(true);
                output_size.set_text(&format!("{} × {} px", output.0, output.1));
            }
        })
    };
    sync();
    (card, sync)
}

// ── Transform ───────────────────────────────────────────────────────

/// A slider naming its unit in the readout: the Linux angle/percent rows.
fn unit_slider(
    label: &str,
    min: f64,
    max: f64,
    initial: f64,
    suffix: &'static str,
    scale: f64,
) -> FilledSlider {
    let slider = FilledSlider::new(label, min, max, 1.0, 1.0, 0, scale).with_suffix(suffix);
    slider.set_value(initial);
    slider
}

/// The Transform disclosure: the still image's frozen camera pose. Yaw,
/// pitch and roll swing the card, perspective leans it once the first two
/// move off zero, and the pad plus the X/Y sliders place it.
pub(super) fn transform_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    reveal: Option<&RevealAction>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));

    let studio_hint =
        hint("Studio preview. A non-default rendered pose needs activation for final images.");
    body.append(&studio_hint);

    let yaw = unit_slider(&t("Yaw"), -24.0, 24.0, 0.0, "°", scale);
    let pitch = unit_slider(&t("Pitch"), -24.0, 24.0, 0.0, "°", scale);
    let roll = unit_slider(&t("Roll"), -24.0, 24.0, 0.0, "°", scale);
    let perspective = unit_slider(&t("Perspective"), 0.0, 100.0, 18.0, "%", scale);
    let position_x = unit_slider(&t("X"), -1000.0, 1000.0, 0.0, "", scale);
    let position_y = unit_slider(&t("Y"), -1000.0, 1000.0, 0.0, "", scale);

    // The Linux body is two labelled groups inside the one disclosure:
    // Rotation & Perspective, then the position field, then Reset.
    let rotation_title = subheader("Rotation & Perspective");
    body.append(&rotation_title);
    body.append(&yaw.widget());
    body.append(&pitch.widget());
    body.append(&roll.widget());
    body.append(&perspective.widget());
    let perspective_hint = hint("Tilt the image with Yaw or Pitch before adjusting perspective.");
    body.append(&perspective_hint);

    let position_title = subheader("Position");
    body.append(&position_title);
    let on_point: Rc<dyn Fn(f64, f64)> = {
        let host = host.cloned();
        Rc::new(move |x, y| {
            if let Some(host) = &host {
                host.mutate(|st| {
                    let mut pose = st.static_image_transform;
                    pose.pos_x = x;
                    pose.pos_y = y;
                    st.set_static_image_transform(pose);
                });
            }
        })
    };
    let (begin, end) = transform_interaction(host.cloned());
    let (pad, pad_position) = position_pad(scale, on_point, begin.clone(), end.clone());
    body.append(&pad);
    body.append(&position_x.widget());
    body.append(&position_y.widget());

    let edit_hint = hint("The saved camera pose is paused while drawing.");
    body.append(&edit_hint);
    let reset = Button::new();
    reset.add_css_class("image-editor-transform-reset");
    reset.set_has_frame(false);
    reset.set_halign(Align::End);
    let reset_content = GtkBox::new(Orientation::Horizontal, px(5.0, scale));
    let reset_icon = Image::from_icon_name(icon_names::custom::EDIT_UNDO_SYMBOLIC);
    reset_icon.set_pixel_size(px(13.0, scale));
    reset_content.append(&reset_icon);
    reset_content.append(&Label::new(Some(&t("Reset transforms"))));
    reset.set_child(Some(&reset_content));
    reset.connect_clicked({
        let host = host.cloned();
        move |_| {
            if let Some(host) = &host {
                host.set_tool(crate::capture::editor::types::Tool::Background);
                host.mutate(|st| {
                    st.set_static_image_transform(Default::default());
                });
            }
        }
    });
    body.append(&reset);

    for (index, slider) in [&yaw, &pitch, &roll, &perspective, &position_x, &position_y]
        .into_iter()
        .enumerate()
    {
        slider.on_interaction(begin.clone(), end.clone());
        slider.enable_keyboard(if index < 3 {
            5.0
        } else if index == 3 {
            10.0
        } else {
            100.0
        });
        let host = host.cloned();
        slider.on_change(Rc::new(move |value| {
            if let Some(host) = &host {
                host.mutate(|st| {
                    let mut pose = st.static_image_transform;
                    match index {
                        0 => pose.yaw = value,
                        1 => pose.pitch = value,
                        2 => pose.roll = value,
                        3 => pose.perspective = value / 100.0,
                        4 => pose.pos_x = value / 1000.0,
                        _ => pose.pos_y = value / 1000.0,
                    }
                    st.set_static_image_transform(pose);
                });
            }
        }));
    }
    let card = disclosure_row_with_badge("Transform", &body, scale, true, reveal);
    let sync = {
        let card = card.clone();
        let host = host.cloned();
        let studio_status = Cell::new((
            std::time::Instant::now(),
            crate::studio_entitlement::studio_unlocked(),
        ));
        Rc::new(move || {
            let pose = host
                .as_ref()
                .and_then(|host| host.read(|st| st.static_image_transform));
            card.set_sensitive(pose.is_some());
            let pose = pose.unwrap_or_default();
            yaw.set_value(pose.yaw);
            pitch.set_value(pose.pitch);
            roll.set_value(pose.roll);
            perspective.set_value(pose.perspective * 100.0);
            position_x.set_value(pose.pos_x * 1000.0);
            position_y.set_value(pose.pos_y * 1000.0);
            if pad_position.replace((pose.pos_x, pose.pos_y)) != (pose.pos_x, pose.pos_y) {
                pad.queue_draw();
            }
            let tilted = pose.yaw.abs() > 1e-7 || pose.pitch.abs() > 1e-7;
            perspective.widget().set_sensitive(tilted);
            perspective_hint.set_visible(!tilted);
            reset.set_sensitive(!pose.is_identity());
            edit_hint.set_visible(!pose.is_identity());
            let (checked, unlocked) = studio_status.get();
            let unlocked = if checked.elapsed() >= std::time::Duration::from_secs(1) {
                let unlocked = crate::studio_entitlement::studio_unlocked();
                studio_status.set((std::time::Instant::now(), unlocked));
                unlocked
            } else {
                unlocked
            };
            studio_hint.set_visible(!unlocked);
        }) as Rc<dyn Fn()>
    };
    (card, sync)
}

type InteractionCallback = Rc<dyn Fn()>;

fn transform_interaction(
    host: Option<Rc<EditorHost>>,
) -> (InteractionCallback, InteractionCallback) {
    let begin_host = host.clone();
    let begin: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(host) = &begin_host {
            if host.read(|st| st.selected_tool)
                != Some(crate::capture::editor::types::Tool::Background)
            {
                host.set_tool(crate::capture::editor::types::Tool::Background);
            }
            host.mutate(|st| st.begin_history_interaction());
        }
    });
    let end: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(host) = &host {
            host.mutate(|st| st.finish_history_interaction());
        }
    });
    (begin, end)
}

/// The Border disclosure: a Sharp / Curved / Round tray that seats the radius
/// slider in steps, and the slider itself for fine control. The radius rounds
/// the image card and every frame style, on transparent canvases too.
pub(super) fn border_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    let corner_row = GtkBox::new(Orientation::Horizontal, 2);
    corner_row.add_css_class("image-editor-border-corner-row");
    corner_row.set_homogeneous(true);
    corner_row.set_hexpand(true);

    let radius = FilledSlider::new(&t("Radius"), 0.0, 40.0, 0.0, 1.0, 0, scale);
    radius
        .widget()
        .set_tooltip_text(Some(&t("Rounds the image card")));
    let (begin, end) = transform_interaction(host.cloned());
    radius.on_interaction(begin.clone(), end.clone());
    radius.enable_keyboard(5.0);

    let mut corner_buttons: Vec<(f64, Button)> = Vec::new();
    for (corner_label, corner_value) in [("Sharp", 0.0), ("Curved", 20.0), ("Round", 40.0)] {
        let cell = GtkBox::new(Orientation::Vertical, px(2.0, scale));
        cell.set_halign(Align::Center);
        let glyph = DrawingArea::new();
        glyph.set_content_width(px(28.0, scale));
        glyph.set_content_height(px(18.0, scale));
        glyph.set_can_target(false);
        glyph.set_draw_func(move |widget, context, width, _height| {
            let color = widget.color();
            context.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()),
            );
            context.set_line_width(1.8);
            context.set_line_cap(gtk4::cairo::LineCap::Round);
            let k = f64::from(width.max(1)) / 28.0;
            let cx = f64::from(width) - 6.0 * k;
            let cy = 4.0 * k;
            match corner_label {
                "Sharp" => {
                    context.move_to(cx - 16.0 * k, cy);
                    context.line_to(cx, cy);
                    context.line_to(cx, cy + 12.0 * k);
                }
                "Curved" => {
                    context.move_to(cx - 16.0 * k, cy);
                    context.curve_to(cx - 3.0 * k, cy, cx, cy + 3.0 * k, cx, cy + 12.0 * k);
                }
                _ => {
                    context.move_to(cx - 16.0 * k, cy);
                    context.line_to(cx - 8.0 * k, cy);
                    context.arc(
                        cx - 8.0 * k,
                        cy + 8.0 * k,
                        8.0 * k,
                        -std::f64::consts::FRAC_PI_2,
                        0.0,
                    );
                    context.line_to(cx, cy + 12.0 * k);
                }
            }
            let _ = context.stroke();
        });
        cell.append(&glyph);
        let corner_text = Label::new(Some(&t(corner_label)));
        corner_text.set_xalign(0.5);
        corner_text.add_css_class("image-editor-border-corner-label");
        cell.append(&corner_text);
        let button = Button::new();
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.add_css_class("image-editor-border-corner-option");
        button.set_tooltip_text(Some(&t(corner_label)));
        button.set_child(Some(&cell));
        button.connect_clicked({
            let host = host.cloned();
            let radius = radius.clone();
            let begin = begin.clone();
            let end = end.clone();
            move |_| {
                radius.set_value(corner_value);
                if let Some(host) = &host {
                    begin();
                    host.mutate(|st| {
                        st.background.radius = corner_value;
                        st.background.changed();
                    });
                    end();
                }
            }
        });
        corner_buttons.push((corner_value, button.clone()));
        corner_row.append(&button);
    }
    body.append(&corner_row);
    body.append(&radius.widget());

    if let Some(host) = host {
        let host = host.clone();
        radius.on_change(Rc::new(move |value| {
            host.mutate(|st| {
                st.background.radius = value;
                st.background.changed();
            });
        }));
    }

    let card = disclosure_row("Border", &body, scale, None);
    let sync = {
        let card = card.clone();
        let host = host.cloned();
        let radius = radius.clone();
        Rc::new(move || {
            let radius_value = host
                .as_ref()
                .and_then(|host| host.read(|st| st.background.radius));
            card.set_sensitive(radius_value.is_some());
            let radius_value = radius_value.unwrap_or(0.0);
            radius.set_value(radius_value);
            let active_corner = if radius_value < 10.0 {
                0.0
            } else if radius_value < 30.0 {
                20.0
            } else {
                40.0
            };
            for (value, button) in &corner_buttons {
                if (*value - active_corner).abs() < 0.5 {
                    button.add_css_class("active-background-option");
                } else {
                    button.remove_css_class("active-background-option");
                }
            }
        }) as Rc<dyn Fn()>
    };
    (card, sync)
}

/// The inset that keeps the whole handle inside the pad at an extreme, shared
/// by the drawing and the pointer mapping so the dot tracks the pointer.
fn marker_margin(width: f64, height: f64) -> f64 {
    19.0_f64.min(width * 0.5).min(height * 0.5)
}

/// A pointer position on one pad axis as a -1..1 value, measured inside the
/// same inset the handle is drawn in.
fn pad_value(pos: f64, size: f64, margin: f64) -> f64 {
    let span = size - margin * 2.0;
    if span <= 0.0 {
        return 0.0;
    }
    ((pos - margin) / span * 2.0 - 1.0).clamp(-1.0, 1.0)
}

/// The camera-framing pad: a soft square with a draggable dot, top-right
/// showing top-right. It reports its normalized position through the handle
/// so Reset can park it back at the origin.
fn position_pad(
    scale: f64,
    on_point: Rc<dyn Fn(f64, f64)>,
    begin: Rc<dyn Fn()>,
    end: Rc<dyn Fn()>,
) -> (DrawingArea, Rc<Cell<(f64, f64)>>) {
    let area = DrawingArea::new();
    area.set_size_request(-1, px(152.0, scale));
    area.set_hexpand(true);
    area.add_css_class("image-editor-position-pad");
    let position: Rc<Cell<(f64, f64)>> = Rc::new(Cell::new((0.0, 0.0)));
    area.set_draw_func({
        let position = position.clone();
        move |area, context, width, height| {
            paint_position_pad(area, context, width, height, &position.get());
        }
    });
    let apply_point = {
        let area = area.clone();
        let position = position.clone();
        move |point_x: f64, point_y: f64| {
            let width = f64::from(area.allocated_width().max(1));
            let height = f64::from(area.allocated_height().max(1));
            let margin = marker_margin(width, height);
            let x = pad_value(point_x, width, margin);
            let y = pad_value(point_y, height, margin);
            position.set((x, y));
            area.queue_draw();
            on_point(x, y);
        }
    };
    let active = Rc::new(Cell::new(false));
    let start_interaction: Rc<dyn Fn()> = {
        let active = active.clone();
        Rc::new(move || {
            if !active.replace(true) {
                begin();
            }
        })
    };
    let end_interaction: Rc<dyn Fn()> = {
        let active = active.clone();
        Rc::new(move || {
            if active.replace(false) {
                end();
            }
        })
    };
    let click = GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let start = start_interaction.clone();
        let apply_point = apply_point.clone();
        move |_, _, x, y| {
            start();
            apply_point(x, y);
        }
    });
    click.connect_released({
        let end = end_interaction.clone();
        move |_, _, _, _| end()
    });
    area.add_controller(click);
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let apply_point = apply_point.clone();
        move |gesture, _, _| {
            start_interaction();
            if let Some((x, y)) = gesture.start_point() {
                apply_point(x, y);
            }
        }
    });
    drag.connect_drag_update(move |gesture, dx, dy| {
        if let Some((start_x, start_y)) = gesture.start_point() {
            apply_point(start_x + dx, start_y + dy);
        }
    });
    drag.connect_drag_end(move |_, _, _| end_interaction());
    area.add_controller(drag);
    area.set_cursor(gtk4::gdk::Cursor::from_name("move", None).as_ref());
    area.set_tooltip_text(Some(&t("Drag to choose what the camera shows")));
    (area, position)
}

/// The pad body: a soft raised square, the origin cross at centre, and the
/// shared soft-white handle at the chosen camera position.
pub(super) fn paint_position_pad(
    widget: &DrawingArea,
    context: &CairoContext,
    width: i32,
    height: i32,
    position: &(f64, f64),
) {
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    let light = widget_is_light(widget);
    rounded_rect(context, 0.0, 0.0, width, height, 10.0);
    if light {
        context.set_source_rgba(0.11, 0.13, 0.16, 0.10);
    } else {
        context.set_source_rgba(1.0, 1.0, 1.0, 0.07);
    }
    let _ = context.fill_preserve();
    // Match the idle filled portion of FillSlider across the whole pad.
    if light {
        context.set_source_rgba(0.11, 0.13, 0.16, 0.16);
    } else {
        context.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    }
    let _ = context.fill();

    // Zero, so the field still states its origin without a grid.
    if light {
        context.set_source_rgba(0.11, 0.13, 0.16, 0.16);
    } else {
        context.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    }
    context.set_line_width(1.0);
    for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
        context.move_to(
            width * 0.5 - dx * CENTRE_TICK,
            height * 0.5 - dy * CENTRE_TICK,
        );
        context.line_to(
            width * 0.5 + dx * CENTRE_TICK,
            height * 0.5 + dy * CENTRE_TICK,
        );
    }
    let _ = context.stroke();

    let (pos_x, pos_y) = *position;
    // Leave room for the complete marker at every extreme; the control value
    // still reaches +/- 1 exactly when the pointer reaches an edge.
    let margin = marker_margin(width, height);
    let x = margin + (pos_x + 1.0) * 0.5 * (width - margin * 2.0);
    let y = margin + (pos_y + 1.0) * 0.5 * (height - margin * 2.0);
    paint_soft_handle(context, x, y);
}

/// Half the handle's side; its soft square matches the Motion pads' shared
/// marker so every point the inspector can choose draws the same way.
const HANDLE_HALF: f64 = 13.0;
/// Corner radius: a soft square, not a disc.
const HANDLE_RADIUS: f64 = 9.0;
/// Arm of the field's centre cross.
const CENTRE_TICK: f64 = 5.0;

/// The marker: one plain white soft square over a blurred shadow. No ring,
/// no core, one colour, so it reads as the chosen point rather than a
/// second widget parked on the pad.
pub(super) fn paint_soft_handle(context: &CairoContext, x: f64, y: f64) {
    let shadow = gtk4::cairo::RadialGradient::new(
        x,
        y + 2.0,
        HANDLE_HALF * 0.35,
        x,
        y + 2.0,
        HANDLE_HALF * 1.9,
    );
    shadow.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.42);
    shadow.add_color_stop_rgba(0.55, 0.0, 0.0, 0.0, 0.18);
    shadow.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    context.set_source(&shadow).ok();
    context.arc(x, y + 2.0, HANDLE_HALF * 1.9, 0.0, std::f64::consts::TAU);
    let _ = context.fill();

    rounded_rect(
        context,
        x - HANDLE_HALF,
        y - HANDLE_HALF,
        HANDLE_HALF * 2.0,
        HANDLE_HALF * 2.0,
        HANDLE_RADIUS,
    );
    context.set_source_rgb(1.0, 1.0, 1.0);
    let _ = context.fill();
}

/// Shadows toward the ancestor carrying the theme class, then stops.
pub(super) fn widget_is_light(widget: &DrawingArea) -> bool {
    let mut current = Some(widget.clone().upcast::<gtk4::Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

// ── Shadow ──────────────────────────────────────────────────────────

/// The Shadow disclosure: one shadow cast by the image onto the background.
/// The pills pick a falloff style, the opacity dials it, and the light pad
/// places the light; the shadow falls opposite the dot.
pub(super) fn shadow_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    reveal: Option<&RevealAction>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    let syncing = Rc::new(Cell::new(false));
    let (begin, end) = transform_interaction(host.cloned());
    let pills = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    pills.add_css_class("image-editor-preset-row");
    pills.set_homogeneous(true);
    let mut first: Option<ToggleButton> = None;
    let mut buttons = Vec::new();
    for preset in MotionSceneShadowPreset::ALL {
        let pill = ToggleButton::with_label(&t(preset.label()));
        pill.add_css_class("image-editor-preset-pill");
        pill.set_has_frame(false);
        pill.set_hexpand(true);
        if let Some(first) = &first {
            pill.set_group(Some(first));
        } else {
            first = Some(pill.clone());
        }
        pill.set_active(preset == MotionSceneShadowPreset::None);
        pill.connect_toggled({
            let host = host.cloned();
            let syncing = syncing.clone();
            move |pill| {
                if !pill.is_active() || syncing.get() {
                    return;
                }
                if let Some(host) = &host {
                    if host.read(|st| st.selected_tool)
                        != Some(crate::capture::editor::types::Tool::Background)
                    {
                        host.set_tool(crate::capture::editor::types::Tool::Background);
                    }
                    host.mutate(|st| {
                        let mut shadow = st.scene_shadow.clone();
                        shadow.select_preset(preset);
                        st.set_scene_shadow(shadow);
                    });
                }
            }
        });
        pills.append(&pill);
        buttons.push((preset, pill));
    }
    body.append(&pills);

    let opacity = unit_slider(&t("Opacity"), 0.0, 100.0, 100.0, "%", scale);
    opacity.on_interaction(begin.clone(), end.clone());
    opacity.enable_keyboard(10.0);
    opacity.on_change({
        let host = host.cloned();
        Rc::new(move |value| {
            if let Some(host) = &host {
                host.mutate(|st| {
                    let mut shadow = st.scene_shadow.clone();
                    shadow.opacity = value / 100.0;
                    st.set_scene_shadow(shadow);
                });
            }
        })
    });
    body.append(&opacity.widget());

    let light_title = Label::new(Some(&t("Adjust Light")));
    light_title.add_css_class("image-editor-section-title");
    light_title.set_xalign(0.0);
    body.append(&light_title);
    let on_light = {
        let host = host.cloned();
        Rc::new(move |x, y| {
            if let Some(host) = &host {
                host.mutate(|st| {
                    let mut shadow = st.scene_shadow.clone();
                    shadow.light = (x, y);
                    st.set_scene_shadow(shadow);
                });
            }
        }) as Rc<dyn Fn(f64, f64)>
    };
    let (pad, light) = light_pad(px(136.0, scale), on_light, begin, end);
    body.append(&pad);
    let no_background_hint = hint("Add a background and padding to see the shadow.");
    body.append(&no_background_hint);

    let card = disclosure_row_with_badge("Shadow", &body, scale, true, reveal);
    let sync = {
        let card = card.clone();
        let host = host.cloned();
        Rc::new(move || {
            let state = host.as_ref().and_then(|host| {
                host.read(|st| {
                    let layout = st
                        .background
                        .layout(st.working_image.width(), st.working_image.height());
                    (
                        st.scene_shadow.clone(),
                        st.background.has_fill(),
                        layout.image_x > 0.0 || layout.image_y > 0.0,
                    )
                })
            });
            card.set_sensitive(state.is_some());
            let (shadow, has_fill, has_margin) =
                state.unwrap_or_else(|| (MotionSceneShadow::default(), false, false));
            syncing.set(true);
            for (preset, button) in &buttons {
                button.set_active(*preset == shadow.preset);
            }
            opacity.set_value(shadow.opacity * 100.0);
            if light.replace(shadow.light) != shadow.light {
                pad.queue_draw();
            }
            no_background_hint.set_text(&t(if has_fill {
                "Increase padding to reveal the shadow."
            } else {
                "Add a background and padding to see the shadow."
            }));
            no_background_hint.set_visible(!has_margin);
            syncing.set(false);
        }) as Rc<dyn Fn()>
    };
    (card, sync)
}

/// The "Adjust Light" pad: a dark rounded square with a draggable dot. The
/// dot is the light, so the cast falls on the opposite side of the card.
fn light_pad(
    edge: i32,
    on_point: Rc<dyn Fn(f64, f64)>,
    begin: InteractionCallback,
    end: InteractionCallback,
) -> (DrawingArea, Rc<Cell<(f64, f64)>>) {
    let area = DrawingArea::new();
    area.set_size_request(edge, edge);
    area.set_hexpand(true);
    area.set_halign(Align::Fill);
    area.add_css_class("image-editor-light-pad");
    let light: Rc<Cell<(f64, f64)>> = Rc::new(Cell::new((0.65, 0.65)));
    area.set_draw_func({
        let light = light.clone();
        move |widget, context, width, height| {
            paint_light_pad(widget, context, width, height, &light.get());
        }
    });
    let move_light = {
        let area = area.clone();
        let light = light.clone();
        let on_point = on_point.clone();
        move |x: f64, y: f64| {
            let width = f64::from(area.allocated_width());
            let height = f64::from(area.allocated_height());
            let size = width.min(height).max(1.0);
            let origin_x = (width - size) * 0.5;
            let origin_y = (height - size) * 0.5;
            let dot = size * 0.072;
            let travel = (size * 0.5 - dot * 2.0).max(1.0);
            let position = (
                ((x - origin_x - size * 0.5) / travel).clamp(-1.0, 1.0),
                ((y - origin_y - size * 0.5) / travel).clamp(-1.0, 1.0),
            );
            light.set(position);
            area.queue_draw();
            on_point(position.0, position.1);
        }
    };
    let active = Rc::new(Cell::new(false));
    let start: Rc<dyn Fn()> = {
        let active = active.clone();
        Rc::new(move || {
            if !active.replace(true) {
                begin();
            }
        })
    };
    let stop: Rc<dyn Fn()> = {
        let active = active.clone();
        Rc::new(move || {
            if active.replace(false) {
                end();
            }
        })
    };
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let move_light = move_light.clone();
        let start = start.clone();
        move |gesture, _, _| {
            start();
            if let Some((x, y)) = gesture.start_point() {
                move_light(x, y);
            }
        }
    });
    drag.connect_drag_update({
        let move_light = move_light.clone();
        move |gesture, dx, dy| {
            if let Some((start_x, start_y)) = gesture.start_point() {
                move_light(start_x + dx, start_y + dy);
            }
        }
    });
    drag.connect_drag_end({
        let stop = stop.clone();
        move |_, _, _| stop()
    });
    area.add_controller(drag);
    let click = GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let move_light = move_light.clone();
        let start = start.clone();
        move |_, _, x, y| {
            start();
            move_light(x, y);
        }
    });
    click.connect_released({
        let stop = stop.clone();
        move |_, _, _, _| stop()
    });
    area.add_controller(click);
    area.set_cursor(gtk4::gdk::Cursor::from_name("move", None).as_ref());
    area.set_tooltip_text(Some(&t("Move the light to direct the shadow")));
    area.set_focusable(true);
    let keyboard = gtk4::EventControllerKey::new();
    keyboard.connect_key_pressed({
        let light = light.clone();
        let area = area.clone();
        move |_, key, _, modifiers| {
            let step = if modifiers.contains(gtk4::gdk::ModifierType::SHIFT_MASK) {
                0.2
            } else {
                0.05
            };
            let (mut x, mut y) = light.get();
            match key {
                gtk4::gdk::Key::Left => x -= step,
                gtk4::gdk::Key::Right => x += step,
                gtk4::gdk::Key::Up => y -= step,
                gtk4::gdk::Key::Down => y += step,
                gtk4::gdk::Key::Home => {
                    x = 0.0;
                    y = 0.0;
                }
                _ => return gtk4::glib::Propagation::Proceed,
            }
            let position = (x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
            light.set(position);
            area.queue_draw();
            start();
            on_point(position.0, position.1);
            stop();
            gtk4::glib::Propagation::Stop
        }
    });
    area.add_controller(keyboard);
    (area, light)
}

fn paint_light_pad(
    widget: &DrawingArea,
    context: &CairoContext,
    width: i32,
    height: i32,
    light: &(f64, f64),
) {
    let width = f64::from(width);
    let height = f64::from(height);
    let size = width.min(height);
    if size < 8.0 {
        return;
    }
    let pad_x = (width - size) * 0.5;
    let pad_y = (height - size) * 0.5;
    rounded_rect(context, pad_x, pad_y, size, size, size * 0.10);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    let _ = context.fill();
    if widget.has_focus() {
        rounded_rect(
            context,
            pad_x + 0.5,
            pad_y + 0.5,
            size - 1.0,
            size - 1.0,
            size * 0.10,
        );
        context.set_source_rgba(0.91, 0.57, 0.36, 0.9);
        context.set_line_width(1.0);
        let _ = context.stroke();
    }

    let (lx, ly) = *light;
    let dot = size * 0.072;
    let travel = (size * 0.5 - dot * 2.0).max(1.0);
    context.arc(
        pad_x + size * 0.5 + lx.clamp(-1.0, 1.0) * travel,
        pad_y + size * 0.5 + ly.clamp(-1.0, 1.0) * travel,
        dot,
        0.0,
        std::f64::consts::TAU,
    );
    context.set_source_rgba(0.86, 0.86, 0.88, 1.0);
    let _ = context.fill();
}

// ── Style ───────────────────────────────────────────────────────────

fn paint_style_swatch(context: &CairoContext, width: f64, height: f64, style: FrameStyle) {
    if width < 2.0 || height < 2.0 {
        return;
    }
    let k = width / 56.0;
    let (card_w, card_h) = (34.0 * k, 22.0 * k);
    let layout = Layout {
        width,
        height,
        image_x: (width - card_w) / 2.0,
        image_y: (height - card_h) / 2.0,
        radius: 5.0 * k,
    };
    let mut geometry = crate::capture::editor::style_render::StyleGeometry::new(
        layout,
        card_w,
        card_h,
        Default::default(),
        style,
    );
    geometry.border_unit = 0.32 * k;
    geometry.backing_unit = 0.32 * k;
    geometry.over_fill = true;
    geometry.paint_backings(context);
    geometry.paint_underlay(context);
    context.set_source_rgba(0.82, 0.82, 0.84, 1.0);
    crate::capture::editor::render::rounded_rect_path(
        context,
        layout.image_x,
        layout.image_y,
        card_w,
        card_h,
        layout.radius,
    );
    context.fill().ok();
    geometry.paint_frame(context);
}

/// The Style disclosure: one tile per frame-style preset, three per row.
/// The chosen tile carries the accent ring; the swatch paints the preset.
pub(super) fn style_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    backdrop: Option<BackdropAction>,
    reveal: Option<&RevealAction>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    let grid = Grid::new();
    grid.add_css_class("image-editor-frame-grid");
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(px(6.0, scale).max(0) as u32);
    grid.set_row_spacing(px(8.0, scale).max(0) as u32);
    let mut buttons = Vec::new();
    for (index, style) in FrameStyle::ALL.into_iter().enumerate() {
        let cell = GtkBox::new(Orientation::Vertical, px(4.0, scale));
        cell.set_hexpand(false);
        cell.set_halign(Align::Center);
        let preview = DrawingArea::builder()
            .content_width(px(56.0, scale))
            .content_height(px(44.0, scale))
            .build();
        preview.set_can_target(false);
        preview.set_draw_func(move |_, context, width, height| {
            paint_style_swatch(context, f64::from(width), f64::from(height), style);
        });
        // Linux keeps the swatch alone in the hover-tinted button, with the
        // name below it outside the tint.
        let button = Button::new();
        button.set_has_frame(false);
        button.add_css_class("image-editor-frame-tile");
        button.set_child(Some(&preview));
        button.set_tooltip_text(Some(&t(style.label())));
        button.set_hexpand(false);
        button.set_halign(Align::Center);
        button.connect_clicked({
            let host = host.cloned();
            let backdrop = backdrop.clone();
            move |_| {
                if let Some(host) = &host {
                    if host.read(|st| st.selected_tool)
                        != Some(crate::capture::editor::types::Tool::Background)
                    {
                        host.set_tool(crate::capture::editor::types::Tool::Background);
                    }
                    let empty = host
                        .read(|st| matches!(st.background.fill, Fill::None))
                        .unwrap_or(false);
                    host.mutate(|st| {
                        st.set_frame_style(style);
                    });
                    // A glass or stacked style has nothing to read against on a
                    // bare card: the export would be transparent and sit flush
                    // against the image. Offer the catalog's first wallpaper so
                    // the style lands on the background it was drawn for.
                    if empty && needs_backdrop(style) {
                        if let Some(backdrop) = &backdrop {
                            backdrop();
                        }
                    }
                }
            }
        });
        buttons.push((style, button.clone()));
        let label = Label::new(Some(&t(style.label())));
        label.add_css_class("image-editor-frame-tile-label");
        label.set_xalign(0.5);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_max_width_chars(9);
        cell.append(&button);
        cell.append(&label);
        grid.attach(&cell, (index % 3) as i32, (index / 3) as i32, 1, 1);
    }
    body.append(&grid);
    let card = disclosure_row_with_badge("Style", &body, scale, true, reveal);
    let sync = {
        let card = card.clone();
        let host = host.cloned();
        Rc::new(move || {
            let style = host
                .as_ref()
                .and_then(|host| host.read(|st| st.background.frame_style));
            card.set_sensitive(style.is_some());
            for (preset, button) in &buttons {
                if Some(*preset) == style {
                    button.add_css_class("selected-style");
                } else {
                    button.remove_css_class("selected-style");
                }
            }
        }) as Rc<dyn Fn()>
    };
    (card, sync)
}

// ── Frame ───────────────────────────────────────────────────────────

/// Generic ratio tiles in the expanded picker: the shape is drawn per
/// aspect, capped into a 44×46 box, and selection paints on the shape.
const FRAME_RATIOS: [(&str, FrameRatio, &str); 9] = [
    ("16:9", FrameRatio::new(16, 9), "Widescreen 16:9 output"),
    ("3:2", FrameRatio::new(3, 2), "Photo 3:2 output"),
    ("4:3", FrameRatio::new(4, 3), "Fullscreen 4:3 output"),
    ("5:4", FrameRatio::new(5, 4), "Large format 5:4 output"),
    ("1:1", FrameRatio::new(1, 1), "Square 1:1 output"),
    ("4:5", FrameRatio::new(4, 5), "Portrait 4:5 output"),
    ("3:4", FrameRatio::new(3, 4), "Portrait 3:4 output"),
    ("2:3", FrameRatio::new(2, 3), "Portrait 2:3 output"),
    ("9:16", FrameRatio::new(9, 16), "Vertical 9:16 output"),
];

/// One platform preset: name, aspect, ratio label, and the exact pixels the
/// platform asks for. Presets sharing an aspect (YouTube's three are all
/// 16:9) draw the same shape; their export size is what tells them apart.
type SocialTile = (&'static str, FrameRatio, &'static str, (u32, u32));

/// The tiles of one social section.
type SocialTiles = &'static [SocialTile];

/// The platform preset rows, sized the way the Linux editor's presets are.
const SOCIAL_SECTIONS: [(&str, SocialTiles); 4] = [
    (
        "Instagram",
        &[
            ("Post", FrameRatio::new(1, 1), "1:1", (1080, 1080)),
            ("Portrait", FrameRatio::new(4, 5), "4:5", (1080, 1350)),
            ("Story", FrameRatio::new(9, 16), "9:16", (1080, 1920)),
        ],
    ),
    (
        "Twitter",
        &[
            ("Tweet", FrameRatio::new(16, 9), "16:9", (1200, 675)),
            ("Cover", FrameRatio::new(3, 1), "3:1", (1500, 500)),
        ],
    ),
    (
        "YouTube",
        &[
            ("Banner", FrameRatio::new(16, 9), "16:9", (2560, 1440)),
            ("Thumbnail", FrameRatio::new(16, 9), "16:9", (1280, 720)),
            ("Video", FrameRatio::new(16, 9), "16:9", (1920, 1080)),
        ],
    ),
    (
        "Pinterest",
        &[
            ("Long", FrameRatio::new(10, 21), "10:21", (1000, 2100)),
            ("Optimal", FrameRatio::new(2, 3), "2:3", (1000, 1500)),
            ("Square", FrameRatio::new(1, 1), "1:1", (1000, 1000)),
        ],
    ),
];

/// Draw one preset's shape, filling and ringing it when selected.
fn paint_ratio_shape(context: &CairoContext, width: f64, height: f64, aspect: f64, selected: bool) {
    if width < 2.0 || height < 2.0 {
        return;
    }
    let max_w = width - 2.0;
    let max_h = height - 2.0;
    let (draw_w, draw_h) = if aspect >= 1.0 {
        (max_w, (max_w / aspect).max(10.0).min(max_h))
    } else {
        ((max_h * aspect).max(10.0).min(max_w), max_h)
    };
    let x = (width - draw_w) * 0.5;
    let y = (height - draw_h) * 0.5;
    context.set_source_rgba(1.0, 1.0, 1.0, if selected { 0.18 } else { 0.13 });
    rounded_rect(context, x + 0.5, y + 0.5, draw_w - 1.0, draw_h - 1.0, 8.0);
    let _ = context.fill();
    if selected {
        context.set_source_rgb(0.75, 0.40, 0.25);
        context.set_line_width(2.0);
        rounded_rect(context, x + 1.5, y + 1.5, draw_w - 3.0, draw_h - 3.0, 7.0);
        let _ = context.stroke();
    }
}

fn frame_tile(
    aspect: f64,
    name: &str,
    sublabel: Option<&str>,
    tooltip: &str,
    selection: &TileSelection,
    index: usize,
    scale: f64,
) -> Button {
    let cell = GtkBox::new(Orientation::Vertical, px(4.0, scale));
    cell.set_hexpand(false);
    cell.set_halign(Align::Center);
    let flag = Rc::new(Cell::new(false));
    let shape = DrawingArea::new();
    let (shape_w, shape_h) = if aspect >= 1.0 {
        (44.0, (44.0 / aspect).max(10.0))
    } else {
        ((46.0 * aspect).max(10.0), 46.0)
    };
    shape.set_content_width(px(shape_w.min(44.0).ceil(), scale));
    shape.set_content_height(px(shape_h.min(46.0).ceil(), scale));
    shape.set_can_target(false);
    shape.add_css_class("image-editor-frame-shape");
    shape.set_draw_func({
        let flag = flag.clone();
        move |_, context, width, height| {
            paint_ratio_shape(
                context,
                f64::from(width),
                f64::from(height),
                aspect,
                flag.get(),
            );
        }
    });
    selection.push(flag.clone(), &shape);
    cell.append(&shape);
    let label = Label::new(Some(name));
    label.add_css_class("image-editor-frame-tile-label");
    label.set_xalign(0.5);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_max_width_chars(8);
    cell.append(&label);
    if let Some(second) = sublabel {
        let bottom = Label::new(Some(second));
        bottom.add_css_class("image-editor-frame-sublabel");
        bottom.set_xalign(0.5);
        bottom.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        bottom.set_max_width_chars(8);
        cell.append(&bottom);
    }
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("image-editor-frame-tile");
    button.set_child(Some(&cell));
    button.set_tooltip_text(Some(tooltip));
    button.set_hexpand(false);
    button.set_halign(Align::Center);
    button.connect_clicked({
        let selection = selection.clone();
        let flag = flag.clone();
        let shape = shape.clone();
        move |_| selection.clicked(index, &flag, &shape)
    });
    button
}

/// One platform section header inside the expanded grid, e.g. Instagram.
fn subheader(text: &str) -> Label {
    let label = Label::new(Some(&t(text)));
    label.add_css_class("image-editor-frame-subheader");
    label.set_xalign(0.0);
    label
}

fn frame_separator() -> GtkBox {
    let rule = GtkBox::new(Orientation::Horizontal, 0);
    rule.add_css_class("image-editor-frame-separator");
    rule
}

/// The Frame disclosure: collapsed W/H inputs plus an expandable ratio
/// grid whose tiles change the aspect ratio rather than a fixed pixel size.
fn frame_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    backdrop: Option<BackdropAction>,
    motion: Rc<Cell<bool>>,
    reveal: Option<&RevealAction>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(8.0, scale));

    body.append(&hint(
        "Ratio presets change the aspect ratio; platform presets also export at the size that platform asks for. W/H shows the export size. Click the selected preset again to reset.",
    ));
    // Static images need a fill behind a frame: without one the frame is just
    // empty canvas. Motion frames its own backdrop, so it never asks.
    let notice = GtkBox::new(Orientation::Vertical, px(6.0, scale));
    notice.append(&hint(
        "Frame sizes need a background in image mode. Add one to change the canvas size.",
    ));
    let add_background = Button::with_label(&t("Add a background"));
    add_background.set_has_frame(false);
    add_background.add_css_class("image-editor-frame-add-background");
    if let Some(backdrop) = backdrop.clone() {
        add_background.connect_clicked(move |_| backdrop());
    } else {
        add_background.set_sensitive(false);
    }
    notice.append(&add_background);
    notice.set_visible(false);
    body.append(&notice);

    let dim_row = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    dim_row.add_css_class("image-editor-dim-row");
    let mut dimensions = Vec::new();
    for unit in ["W", "H"] {
        let pill = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
        pill.add_css_class("image-editor-dim-pill");
        pill.set_hexpand(true);
        pill.set_halign(Align::Fill);
        let unit_label = Label::new(Some(unit));
        unit_label.add_css_class("image-editor-dim-unit");
        pill.append(&unit_label);
        let entry = Entry::new();
        entry.add_css_class("image-editor-dim-entry");
        // Read-only rather than insensitive, like the Linux static panel:
        // the entries keep normal entry text and only ever summarize.
        entry.set_editable(false);
        entry.set_focusable(false);
        entry.set_width_chars(4);
        entry.set_max_width_chars(4);
        entry.set_tooltip_text(Some(&t(match unit {
            "W" => "Image export width; select a preset to change the aspect ratio",
            _ => "Image export height; select a preset to change the aspect ratio",
        })));
        pill.append(&entry);
        dimensions.push(entry);
        dim_row.append(&pill);
    }
    let expand_button = Button::new();
    expand_button.set_has_frame(false);
    expand_button.add_css_class("image-editor-frame-expand");
    // A bundled chevron keeps the disclosure marker on the panel's icon grid,
    // so it follows the theme and never depends on the face carrying U+2304.
    let expand_icon = Image::from_icon_name("chevron-down-regular");
    expand_icon.set_pixel_size(px(12.0, scale));
    expand_button.set_child(Some(&expand_icon));
    expand_button.set_tooltip_text(Some(&t("More frame sizes")));
    let revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .transition_duration(120)
        .build();
    revealer.set_hexpand(false);
    revealer.set_halign(Align::Fill);
    revealer.set_reveal_child(false);
    expand_button.connect_clicked({
        let revealer = revealer.clone();
        let icon = expand_icon.clone();
        move |_| {
            let revealed = revealer.reveals_child();
            revealer.set_reveal_child(!revealed);
            icon.set_icon_name(Some(if revealed {
                "chevron-down-regular"
            } else {
                "chevron-up-regular"
            }));
        }
    });
    dim_row.append(&expand_button);
    body.append(&dim_row);

    let expanded = GtkBox::new(Orientation::Vertical, px(10.0, scale));
    expanded.add_css_class("image-editor-frame-expanded");
    let selection = TileSelection::new();
    // One selection namespace across both grids, so a generic ratio and a
    // social size can never both carry the ring.
    let tile_index: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let next_index = {
        let tile_index = tile_index.clone();
        move || {
            let index = tile_index.get();
            tile_index.set(index + 1);
            index
        }
    };

    let grid = Grid::new();
    grid.add_css_class("image-editor-frame-grid");
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(px(6.0, scale).max(0) as u32);
    grid.set_row_spacing(px(8.0, scale).max(0) as u32);
    for (row, (ratio, aspect, _tooltip)) in FRAME_RATIOS.into_iter().enumerate() {
        // Static frames name the image ratio they pick, not an export size:
        // the tooltip carries the same line the Linux panel builds.
        let tooltip = tfmt(
            "{name}: {ratio} image aspect ratio",
            &[("name", ratio), ("ratio", ratio)],
        );
        let tile = frame_tile(
            aspect.aspect(),
            ratio,
            None,
            &tooltip,
            &selection,
            next_index(),
            scale,
        );
        wire_frame_tile(&tile, aspect, None, &selection, host);
        grid.attach(&tile, (row % 3) as i32, (row / 3) as i32, 1, 1);
    }
    expanded.append(&grid);

    for (platform, tiles) in SOCIAL_SECTIONS.into_iter() {
        expanded.append(&frame_separator());
        expanded.append(&subheader(platform));
        let grid = Grid::new();
        grid.add_css_class("image-editor-frame-grid");
        grid.set_column_homogeneous(true);
        grid.set_column_spacing(px(6.0, scale).max(0) as u32);
        grid.set_row_spacing(px(8.0, scale).max(0) as u32);
        for (column, (name, aspect, ratio, (width, height))) in tiles.iter().enumerate() {
            let exports = tfmt(
                "Exports at {width} × {height} px.",
                &[
                    ("width", &width.to_string()),
                    ("height", &height.to_string()),
                ],
            );
            let note = match (platform, *name) {
                ("Pinterest", "Long") => t("10:21 image aspect ratio; long pins may be cropped in feeds. 2:3 is recommended."),
                ("YouTube", "Banner") => t("16:9 image aspect ratio; banners may be cropped on some devices."),
                _ => tfmt(
                    "{name}: {ratio} image aspect ratio",
                    &[("name", *name), ("ratio", *ratio)],
                ),
            };
            let tooltip = format!("{note} {exports}");
            let tile = frame_tile(
                aspect.aspect(),
                name,
                Some(ratio),
                &tooltip,
                &selection,
                next_index(),
                scale,
            );
            wire_frame_tile(&tile, *aspect, Some((*width, *height)), &selection, host);
            grid.attach(&tile, column as i32, 0, 1, 1);
        }
        expanded.append(&grid);
    }
    revealer.set_child(Some(&expanded));
    body.append(&revealer);

    let section = disclosure_row("Frame", &body, scale, reveal);
    section.set_sensitive(host.is_some_and(|host| host.has_document()));
    let host = host.cloned();
    let generation = Cell::new(u64::MAX);
    let sync = {
        let section = section.clone();
        let notice = notice.clone();
        let dim_row = dim_row.clone();
        let revealer = revealer.clone();
        let motion = motion.clone();
        Rc::new(move || {
            let Some(host) = &host else {
                section.set_sensitive(false);
                return;
            };
            section.set_sensitive(host.has_document());
            let needs_background =
                !motion.get() && host.read(|st| !st.background.has_fill()).unwrap_or(false);
            dim_row.set_sensitive(!needs_background);
            revealer.set_sensitive(!needs_background);
            notice.set_visible(needs_background);
            if host.read(|st| st.background.frame_aspect.is_none()) == Some(true) {
                selection.clear();
            }
            if generation.replace(host.session_generation.get()) != host.session_generation.get() {
                selection.clear();
            }
            if let Some((width, height)) = host.read(|st| st.export_dimensions(SourceUpscale::Off))
            {
                dimensions[0].set_text(&width.to_string());
                dimensions[1].set_text(&height.to_string());
            } else {
                dimensions[0].set_text("");
                dimensions[1].set_text("");
            }
        }) as Rc<dyn Fn()>
    };
    (section, sync)
}

/// The frame picker the bottom frame chip opens: W/H readouts above the
/// always-visible ratio and platform grids. It shares the Frame disclosure's
/// tiles and selection namespace, so picking here and in Motion's Appearance
/// card stays one choice.
pub(super) fn build_frame_picker(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let body = GtkBox::new(Orientation::Vertical, px(10.0, scale));
    body.add_css_class("image-editor-frame-popover-body");
    body.set_hexpand(false);

    let notice = hint(
        "Frame sizes need a background in image mode. Add one in Appearance to change the canvas size.",
    );
    notice.set_visible(false);
    body.append(&notice);

    let dim_row = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    dim_row.add_css_class("image-editor-dim-row");
    let mut dimensions = Vec::new();
    for unit in ["W", "H"] {
        let pill = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
        pill.add_css_class("image-editor-dim-pill");
        pill.set_hexpand(true);
        pill.set_halign(Align::Fill);
        let unit_label = Label::new(Some(unit));
        unit_label.add_css_class("image-editor-dim-unit");
        pill.append(&unit_label);
        let entry = Entry::new();
        entry.add_css_class("image-editor-dim-entry");
        entry.set_editable(false);
        entry.set_focusable(false);
        entry.set_width_chars(4);
        entry.set_max_width_chars(4);
        entry.set_hexpand(true);
        pill.append(&entry);
        dimensions.push(entry);
        dim_row.append(&pill);
    }
    body.append(&dim_row);

    let expanded = GtkBox::new(Orientation::Vertical, px(10.0, scale));
    expanded.add_css_class("image-editor-frame-expanded");
    let selection = TileSelection::new();
    let tile_index: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let next_index = {
        let tile_index = tile_index.clone();
        move || {
            let index = tile_index.get();
            tile_index.set(index + 1);
            index
        }
    };
    let grid = Grid::new();
    grid.add_css_class("image-editor-frame-grid");
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(px(6.0, scale).max(0) as u32);
    grid.set_row_spacing(px(8.0, scale).max(0) as u32);
    for (row, (ratio, aspect, _tooltip)) in FRAME_RATIOS.into_iter().enumerate() {
        let tooltip = tfmt(
            "{name}: {ratio} image aspect ratio",
            &[("name", ratio), ("ratio", ratio)],
        );
        let tile = frame_tile(
            aspect.aspect(),
            ratio,
            None,
            &tooltip,
            &selection,
            next_index(),
            scale,
        );
        wire_frame_tile(&tile, aspect, None, &selection, host);
        grid.attach(&tile, (row % 3) as i32, (row / 3) as i32, 1, 1);
    }
    expanded.append(&grid);
    for (platform, tiles) in SOCIAL_SECTIONS.into_iter() {
        expanded.append(&frame_separator());
        expanded.append(&subheader(platform));
        let grid = Grid::new();
        grid.add_css_class("image-editor-frame-grid");
        grid.set_column_homogeneous(true);
        grid.set_column_spacing(px(6.0, scale).max(0) as u32);
        grid.set_row_spacing(px(8.0, scale).max(0) as u32);
        for (column, (name, aspect, ratio, (width, height))) in tiles.iter().enumerate() {
            let exports = tfmt(
                "Exports at {width} × {height} px.",
                &[
                    ("width", &width.to_string()),
                    ("height", &height.to_string()),
                ],
            );
            let note = tfmt(
                "{name}: {ratio} image aspect ratio",
                &[("name", *name), ("ratio", *ratio)],
            );
            let tooltip = format!("{note} {exports}");
            let tile = frame_tile(
                aspect.aspect(),
                name,
                Some(ratio),
                &tooltip,
                &selection,
                next_index(),
                scale,
            );
            wire_frame_tile(&tile, *aspect, Some((*width, *height)), &selection, host);
            grid.attach(&tile, column as i32, 0, 1, 1);
        }
        expanded.append(&grid);
    }
    body.append(&expanded);

    let host = host.cloned();
    let generation = Cell::new(u64::MAX);
    let sync = {
        let body = body.clone();
        let notice = notice.clone();
        let dimensions = dimensions.clone();
        Rc::new(move || {
            let Some(host) = &host else {
                body.set_sensitive(false);
                return;
            };
            body.set_sensitive(host.has_document());
            let needs_background = host
                .read(|st| !st.background.has_fill() && st.background.frame_aspect.is_some())
                .unwrap_or(false);
            notice.set_visible(needs_background);
            if host.read(|st| st.background.frame_aspect.is_none()) == Some(true) {
                selection.clear();
            }
            if generation.replace(host.session_generation.get()) != host.session_generation.get() {
                selection.clear();
            }
            if let Some((width, height)) = host.read(|st| st.export_dimensions(SourceUpscale::Off))
            {
                dimensions[0].set_text(&width.to_string());
                dimensions[1].set_text(&height.to_string());
            } else {
                dimensions[0].set_text("");
                dimensions[1].set_text("");
            }
        }) as Rc<dyn Fn()>
    };
    (body, sync)
}

/// The Frame group: a summary chip that opens the shared frame picker in a
/// popover, the way the Linux Appearance panel seats its picker.
pub(super) fn frame_picker_disclosure(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
) -> (GtkBox, Rc<dyn Fn()>) {
    let card = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    card.add_css_class("image-editor-section");
    let header = GtkBox::new(Orientation::Horizontal, px(8.0, scale));
    header.add_css_class("image-editor-disclosure-header");
    let heading = Label::new(Some(&t("Frame")));
    heading.add_css_class("image-editor-section-title");
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    header.append(&heading);
    card.append(&header);

    let (picker_body, picker_sync) = build_frame_picker(scale, host);
    let popover = Popover::new();
    popover.set_has_arrow(true);
    popover.add_css_class("image-editor-frame-popover");
    popover.set_child(Some(&picker_body));

    let chip = Button::new();
    chip.add_css_class("image-editor-frame-chip");
    chip.set_hexpand(true);
    chip.set_halign(Align::Fill);
    chip.set_tooltip_text(Some(&t("Choose a frame ratio")));
    let chip_row = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    let chip_label = Label::new(Some(&t("Original")));
    chip_label.set_xalign(0.0);
    chip_label.set_hexpand(true);
    chip_row.append(&chip_label);
    let chevron = Image::from_icon_name("chevron-right-regular");
    chevron.set_pixel_size(px(12.0, scale));
    chevron.add_css_class("image-editor-disclosure-chevron");
    chip_row.append(&chevron);
    chip.set_child(Some(&chip_row));
    chip.connect_clicked({
        let popover = popover.clone();
        move |_| popover.popup()
    });
    popover.set_parent(&chip);
    card.append(&chip);

    let host = host.cloned();
    let sync: Rc<dyn Fn()> = {
        let chip = chip.clone();
        Rc::new(move || {
            picker_sync();
            let Some(host) = &host else {
                chip.set_sensitive(false);
                return;
            };
            chip.set_sensitive(host.has_document());
            let label = host
                .read(|st| {
                    st.background
                        .frame_aspect
                        .map(|ratio| {
                            if ratio.width > 0 && ratio.height > 0 {
                                format!("{}:{}", ratio.width, ratio.height)
                            } else {
                                t("Original")
                            }
                        })
                        .unwrap_or_else(|| t("Original"))
                })
                .unwrap_or_else(|| t("Original"));
            chip_label.set_text(&label);
        }) as Rc<dyn Fn()>
    };
    (card, sync)
}

/// A tile sets the frame's aspect and, for a platform preset, the exact
/// pixels it exports at. Clicking the selected tile clears both.
fn wire_frame_tile(
    tile: &Button,
    aspect: FrameRatio,
    size: Option<(u32, u32)>,
    selection: &TileSelection,
    host: Option<&Rc<EditorHost>>,
) {
    if let Some(host) = host {
        let host = host.clone();
        let selection = selection.clone();
        tile.connect_clicked(move |_| {
            let selected = selection.selected.get().is_some();
            host.mutate(|st| {
                st.begin_history_interaction();
                st.background.frame_aspect = selected.then_some(aspect);
                st.background.frame_size = size.filter(|_| selected);
                st.background.changed();
                st.finish_history_interaction();
            });
        });
    }
}

/// A rounded stroke-and-fill path helper, same corner recipe everywhere.
fn rounded_rect(context: &CairoContext, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    context.new_sub_path();
    context.arc(
        x + width - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    context.arc(
        x + radius,
        y + height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    context.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        std::f64::consts::PI * 1.5,
    );
    context.close_path();
}
fn background_images_dir() -> Option<PathBuf> {
    crate::video_editor::background::asset_directory()
}

fn wallpaper_thumbs() -> Vec<PathBuf> {
    let Some(dir) = background_images_dir() else {
        return Vec::new();
    };
    let mut thumbs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.starts_with("wallpaper-thumb-")
                                || name.starts_with("gradient-thumb-")
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    thumbs.sort();
    thumbs
}

/// Cover-fit the thumbnail into the tile, clipped to the tile's rounded
/// corners, the way the Linux panel paints its cairo previews.
fn paint_thumbnail(
    context: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    thumbnail: &Pixbuf,
    radius: f64,
) {
    let width = f64::from(width);
    let height = f64::from(height);
    if width < 1.0 || height < 1.0 {
        return;
    }
    rounded_rect(context, 0.0, 0.0, width, height, radius);
    context.clip();
    let source_width = f64::from(thumbnail.width().max(1));
    let source_height = f64::from(thumbnail.height().max(1));
    let cover = (width / source_width).max(height / source_height);
    let draw_width = source_width * cover;
    let draw_height = source_height * cover;
    context.translate((width - draw_width) * 0.5, (height - draw_height) * 0.5);
    context.scale(cover, cover);
    context.set_source_pixbuf(thumbnail, 0.0, 0.0);
    let _ = context.paint();
}

type ResetAction = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// The action that gives a style its backdrop: picks the catalog's first
/// wallpaper the way a tile click would, so the fill, the ring and the loaded
/// preview all follow the normal path.
type BackdropAction = Rc<dyn Fn()>;

/// The fill source the Background panel shows: the kind of fill and the
/// catalog wallpaper it came from.
type FillSource = (u8, Option<String>);

/// Opens or closes one disclosure card, so a look can show the cards it
/// changed and leave the rest closed.
type RevealAction = Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>;

/// Every tile and the None row share one selection.
#[derive(Clone)]
struct Selection {
    tiles: Rc<RefCell<Vec<Button>>>,
    /// The catalog tiles by the wallpaper file they show, so a fill the panel
    /// did not pick still finds its tile.
    wallpapers: Rc<RefCell<Vec<(String, Button)>>>,
    none: Button,
    clear_image: ResetAction,
    confirmed: Rc<RefCell<Option<Button>>>,
    confirmed_none: Rc<Cell<bool>>,
}

impl Selection {
    fn refresh_tile(tile: &Button) {
        if let Some(child) = tile.child() {
            child.queue_draw();
        }
    }

    fn clear_tiles(&self) {
        for tile in self.tiles.borrow().iter() {
            tile.remove_css_class("active-background-option");
            Self::refresh_tile(tile);
        }
        self.none.remove_css_class("active-background-option");
        *self.confirmed.borrow_mut() = None;
        self.confirmed_none.set(false);
    }

    fn clear(&self) {
        for tile in self.tiles.borrow().iter() {
            tile.remove_css_class("active-background-option");
            Self::refresh_tile(tile);
        }
        self.none.add_css_class("active-background-option");
        *self.confirmed.borrow_mut() = None;
        self.confirmed_none.set(true);
        self.reset_image();
    }

    fn select(&self, tile: &Button) {
        for other in self.tiles.borrow().iter() {
            other.remove_css_class("active-background-option");
            Self::refresh_tile(other);
        }
        tile.add_css_class("active-background-option");
        Self::refresh_tile(tile);
        self.none.remove_css_class("active-background-option");
    }

    fn confirm(&self, tile: &Button) {
        *self.confirmed.borrow_mut() = Some(tile.clone());
        self.confirmed_none.set(false);
        self.reset_image();
    }

    fn restore(&self) {
        let tile = self.confirmed.borrow().clone();
        if let Some(tile) = tile {
            self.select(&tile);
        } else {
            for tile in self.tiles.borrow().iter() {
                tile.remove_css_class("active-background-option");
                Self::refresh_tile(tile);
            }
            if self.confirmed_none.get() {
                self.none.add_css_class("active-background-option");
            }
        }
    }

    fn reset_image(&self) {
        if let Some(clear) = self.clear_image.borrow().as_ref() {
            clear();
        }
    }

    /// Show where the document's fill came from without loading a pixel: the
    /// catalog tile that made it, the "None" row, or the page the fill belongs
    /// to. Returns the source page to open, when the fill names one.
    fn show_source(&self, fill: &Fill, wallpaper: Option<&str>) -> Option<&'static str> {
        match fill {
            Fill::None => {
                self.clear_tiles();
                self.none.add_css_class("active-background-option");
                self.confirmed_none.set(true);
                self.reset_image();
                None
            }
            Fill::Custom(_) => {
                self.clear_tiles();
                self.reset_image();
                Some("custom")
            }
            Fill::Image(_) => {
                let tile = wallpaper.and_then(|name| {
                    self.wallpapers
                        .borrow()
                        .iter()
                        .find(|(file, _)| file == name)
                        .map(|(_, tile)| tile.clone())
                });
                match tile {
                    Some(tile) => {
                        self.select(&tile);
                        self.confirm(&tile);
                        Some("wallpapers")
                    }
                    None => {
                        self.clear_tiles();
                        Some("wallpapers")
                    }
                }
            }
        }
    }

    /// Choose the catalog's first tile the way a click would, so the tile's own
    /// handler loads the full image and moves the ring. Returns false when the
    /// catalog is empty and there was nothing to choose.
    fn select_first(&self) -> bool {
        let tile = self.tiles.borrow().first().cloned();
        match tile {
            Some(tile) => {
                tile.emit_clicked();
                true
            }
            None => false,
        }
    }
}

/// One wallpaper thumbnail tile: a fixed square preview whose ring is owned by
/// the panel's single selection rule, like the Linux grid.
fn wallpaper_tile(
    scale: f64,
    path: &std::path::Path,
    selection: &Selection,
    host: Option<&Rc<EditorHost>>,
    clear_custom: &ResetAction,
) -> Button {
    let edge = px(TILE_EDGE, scale);
    let preview = DrawingArea::new();
    preview.set_content_width(edge);
    preview.set_content_height(edge);
    preview.set_size_request(edge, edge);
    preview.set_can_target(false);
    let tile = Button::builder()
        .has_frame(false)
        .focusable(false)
        .tooltip_text(
            path.file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or(""),
        )
        .build();
    let thumbnail: Rc<RefCell<Option<Pixbuf>>> = Rc::new(RefCell::new(None));
    preview.set_draw_func({
        let thumbnail = thumbnail.clone();
        let tile = tile.downgrade();
        move |_, context, width, height| {
            if let Some(pixbuf) = thumbnail.borrow().as_ref() {
                let _ = context.save();
                paint_thumbnail(context, width, height, pixbuf, TILE_RADIUS * scale);
                let _ = context.restore();
            }
            if tile
                .upgrade()
                .is_some_and(|tile| tile.has_css_class("active-background-option"))
            {
                let inset = 1.5 * scale;
                context.set_source_rgb(1.0, 0.486, 0.184);
                context.set_line_width(2.0 * scale);
                rounded_rect(
                    context,
                    inset,
                    inset,
                    f64::from(width) - 2.0 * inset,
                    f64::from(height) - 2.0 * inset,
                    TILE_RADIUS * scale - inset,
                );
                let _ = context.stroke();
            }
        }
    });
    // Defer the thumbnail catalog so opening the editor stays responsive.
    {
        let preview = preview.clone();
        let path = path.to_path_buf();
        gtk4::glib::idle_add_local_once(move || {
            let Some(pixbuf) = Pixbuf::from_file_at_scale(&path, edge * 2, edge * 2, true).ok()
            else {
                return;
            };
            *thumbnail.borrow_mut() = Some(pixbuf);
            preview.queue_draw();
        });
    }

    tile.add_css_class("image-editor-wallpaper-tile");
    tile.set_size_request(edge, edge);
    tile.set_hexpand(false);
    tile.set_halign(Align::Center);
    tile.set_valign(Align::Start);
    tile.set_child(Some(&preview));
    tile.connect_clicked({
        let selection = selection.clone();
        let tile = tile.clone();
        let host = host.cloned();
        let clear_custom = clear_custom.clone();
        let preview_path = path.to_path_buf();
        let path = path.with_file_name(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .replace("-thumb-", "-"),
        );
        let wallpaper_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        move |_| {
            let Some(host) = &host else {
                return;
            };
            if tile.has_css_class("active-background-option") {
                return;
            }
            selection.select(&tile);
            host.load_background(
                path.clone(),
                Some(preview_path.clone()),
                wallpaper_name.clone(),
                {
                    let clear_custom = clear_custom.clone();
                    let selection = selection.clone();
                    let tile = tile.clone();
                    move |_| {
                        if let Some(clear) = clear_custom.borrow().as_ref() {
                            clear();
                        }
                        selection.select(&tile);
                        selection.confirm(&tile);
                    }
                },
                {
                    let selection = selection.clone();
                    move || selection.restore()
                },
            );
        }
    });
    tile
}

/// The Wallpapers page: the catalog in its own fixed-height viewport, four
/// pinned tiles per row.
fn build_wallpaper_page(
    scale: f64,
    selection: &Selection,
    host: Option<&Rc<EditorHost>>,
    clear_custom: &ResetAction,
) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, 0);
    page.set_hexpand(true);

    let grid = Grid::new();
    grid.add_css_class("image-editor-wallpaper-grid");
    // The tile natural sizes stay the grid's: without this a homogeneous
    // column stretches every thumbnail to the panel's width.
    grid.set_hexpand(false);
    grid.set_halign(Align::Fill);
    grid.set_column_homogeneous(true);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        grid.set_column_spacing(px(GRID_GAP, scale).max(0) as u32);
        grid.set_row_spacing(px(GRID_GAP, scale).max(0) as u32);
    }

    for (index, thumb) in wallpaper_thumbs().into_iter().enumerate() {
        let file_name = thumb
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .replace("-thumb-", "-");
        let tile = wallpaper_tile(scale, &thumb, selection, host, clear_custom);
        selection.tiles.borrow_mut().push(tile.clone());
        selection
            .wallpapers
            .borrow_mut()
            .push((file_name, tile.clone()));
        #[allow(clippy::cast_possible_wrap)]
        grid.attach(
            &tile,
            (index % WALLPAPER_COLUMNS) as i32,
            (index / WALLPAPER_COLUMNS) as i32,
            1,
            1,
        );
    }

    let scroller = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .propagate_natural_width(false)
        .propagate_natural_height(false)
        .height_request(px(CATALOG_HEIGHT, scale))
        .child(&grid)
        .build();
    scroller.add_css_class("image-editor-wallpaper-scroll");
    page.append(&scroller);
    page
}

/// The Custom page: the current fill summarized by its swatch, its kind and a
/// trailing Edit pill. The editors behind it live in the video editor's Custom
/// Wallpaper popover on Linux, so this row only ever summarizes.
fn build_custom_page(scale: f64) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, 0);
    page.set_hexpand(true);

    let row = GtkBox::new(Orientation::Horizontal, px(10.0, scale));
    row.add_css_class("image-editor-bg-custom-row");
    row.set_hexpand(true);

    let swatch = GtkBox::new(Orientation::Horizontal, 0);
    swatch.set_size_request(px(28.0, scale), px(28.0, scale));
    swatch.set_valign(Align::Center);
    swatch.add_css_class("image-editor-bg-custom-swatch");

    let kind = Label::new(Some(&t("Color")));
    kind.set_xalign(0.0);
    kind.set_hexpand(true);
    kind.set_valign(Align::Center);
    kind.add_css_class("image-editor-bg-custom-kind");

    let edit = Button::with_label(&t("Edit"));
    edit.add_css_class("image-editor-bg-custom-edit");
    edit.set_has_frame(false);
    edit.set_valign(Align::Center);
    edit.set_sensitive(false);
    edit.set_tooltip_text(Some(&t("Edit custom fill")));

    row.append(&swatch);
    row.append(&kind);
    row.append(&edit);
    page.append(&row);
    page
}

/// The Image page: one full-width chooser row carrying a preview chip, the
/// picker label and the folder affordance.
fn build_image_page(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    selection: &Selection,
    clear_custom: &ResetAction,
    window: &gtk4::ApplicationWindow,
) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, px(6.0, scale));
    page.set_hexpand(true);

    let row = Button::new();
    row.add_css_class("image-editor-bg-image-row");
    row.set_has_frame(false);
    row.set_hexpand(true);
    row.set_sensitive(host.is_some());

    let inner = GtkBox::new(Orientation::Horizontal, px(10.0, scale));
    let thumb = DrawingArea::new();
    thumb.set_content_width(px(28.0, scale));
    thumb.set_content_height(px(28.0, scale));
    thumb.set_valign(Align::Center);
    thumb.add_css_class("image-editor-bg-custom-swatch");
    thumb.add_css_class("image-editor-bg-image-thumb");
    let label = Label::new(Some(&t("Select image...")));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_valign(Align::Center);
    let icon = Image::from_icon_name(icon_names::shipped::FOLDER_OPEN_REGULAR);
    icon.set_pixel_size(px(13.0, scale));
    icon.set_valign(Align::Center);
    icon.add_css_class("image-editor-bg-image-icon");
    inner.append(&thumb);
    inner.append(&label);
    inner.append(&icon);
    row.set_child(Some(&inner));
    let preview: Rc<RefCell<Option<Pixbuf>>> = Rc::new(RefCell::new(None));
    thumb.set_draw_func({
        let preview = preview.clone();
        move |_, context, width, height| {
            if let Some(image) = preview.borrow().as_ref() {
                paint_thumbnail(context, width, height, image, 7.0 * scale);
            }
        }
    });
    *selection.clear_image.borrow_mut() = Some({
        let label = label.clone();
        let thumb = thumb.clone();
        let preview = preview.clone();
        Rc::new(move || {
            label.set_text(&t("Select image..."));
            *preview.borrow_mut() = None;
            thumb.queue_draw();
        })
    });
    if let Some(host) = host {
        let host = host.clone();
        let window = window.clone();
        let selection = selection.clone();
        let clear_custom = clear_custom.clone();
        row.connect_clicked(move |_| {
            let session = host.session_generation.get();
            let chooser = gtk4::FileChooserNative::new(
                Some(&t("Select image")),
                Some(&window),
                gtk4::FileChooserAction::Open,
                Some(&t("Open")),
                Some(&t("Cancel")),
            );
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some(&t("Images")));
            for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
                filter.add_pattern(pattern);
            }
            chooser.add_filter(&filter);
            let host = host.clone();
            let selection = selection.clone();
            let clear_custom = clear_custom.clone();
            let label = label.clone();
            let thumb = thumb.clone();
            let preview = preview.clone();
            chooser.connect_response(move |chooser, response| {
                if response == gtk4::ResponseType::Accept {
                    if let Some(path) = chooser.file().and_then(|file| file.path()) {
                        if host.session_generation.get() == session {
                            let selection = selection.clone();
                            let clear_custom = clear_custom.clone();
                            let label = label.clone();
                            let thumb = thumb.clone();
                            let preview = preview.clone();
                            let failure_selection = selection.clone();
                            let name = path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            host.load_background(
                                path,
                                None,
                                None,
                                move |image| {
                                    if let Some(clear) = clear_custom.borrow().as_ref() {
                                        clear();
                                    }
                                    selection.clear_tiles();
                                    label.set_text(&name);
                                    let small = image::imageops::thumbnail(image, 56, 56);
                                    let (width, height) = small.dimensions();
                                    let bytes = gtk4::glib::Bytes::from_owned(small.into_raw());
                                    *preview.borrow_mut() = Some(Pixbuf::from_bytes(
                                        &bytes,
                                        gtk4::gdk_pixbuf::Colorspace::Rgb,
                                        true,
                                        8,
                                        width as i32,
                                        height as i32,
                                        (width * 4) as i32,
                                    ));
                                    thumb.queue_draw();
                                },
                                move || failure_selection.restore(),
                            );
                        }
                    }
                }
                chooser.hide();
            });
            chooser.show();
        });
    }
    page.append(&row);
    page
}

/// One pill in the fill-source tray, reusing the video editor's Background tab
/// look so the two panels read identically.
fn source_tab(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(&t(label));
    button.add_css_class("image-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button
}

fn build_source_pages(
    scale: f64,
    selection: &Selection,
    host: Option<&Rc<EditorHost>>,
    clear_custom: &ResetAction,
    column: &GtkBox,
    window: &gtk4::ApplicationWindow,
) -> Stack {
    let pages = Stack::new();
    pages.set_hhomogeneous(false);
    pages.set_vhomogeneous(false);
    pages.set_hexpand(true);
    pages.add_named(
        &build_wallpaper_page(scale, selection, host, clear_custom),
        Some("wallpapers"),
    );
    if let Some(host) = host {
        let custom = crate::video_editor::background::Background::default();
        let on_selected = {
            let selection = selection.clone();
            Rc::new(move || {
                selection.clear_tiles();
                selection.reset_image();
            })
        };
        let page = crate::video_editor::custom_fill::build_custom_page(
            scale,
            column,
            &custom,
            on_selected,
        );
        *clear_custom.borrow_mut() = Some(page.clear);
        let state = custom.state();
        let host = host.clone();
        custom.connect(Rc::new(move || {
            if let Some(painter) = state.custom_fill() {
                host.cancel_background_load();
                host.mutate(|st| {
                    // A fresh painter arrives on every tweak and every reopen
                    // of the page, so only the switch into the custom fill is
                    // its own history step.
                    let first_custom = !matches!(st.background.fill, Fill::Custom(_));
                    if first_custom {
                        st.begin_history_interaction();
                    }
                    st.background.set_fill(Fill::Custom(painter));
                    st.background.changed();
                    if first_custom {
                        st.finish_history_interaction();
                    }
                });
            }
        }));
        pages.add_named(&page.widget, Some("custom"));
    } else {
        pages.add_named(&build_custom_page(scale), Some("custom"));
    }
    pages.add_named(
        &build_image_page(scale, host, selection, clear_custom, window),
        Some("image"),
    );
    pages.set_visible_child_name("wallpapers");
    pages
}

/// The Appearance page and the sync that refreshes it.
type AppearancePanel = (GtkBox, Rc<dyn Fn()>, Rc<dyn Fn(bool)>);

/// ── Shared Appearance panel ─────────────────────────────────────────
///
/// The Linux builder is one function for both editors: the static editor
/// docks its Transform preview on the right, Motion uses the same Appearance
/// groups with its live frame tools.
pub(super) fn appearance_panel(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    column: &GtkBox,
    window: &gtk4::ApplicationWindow,
) -> AppearancePanel {
    let motion = Rc::new(Cell::new(false));
    let body = GtkBox::new(Orientation::Vertical, px(10.0, scale));
    body.add_css_class("image-editor-inspector-body");
    body.add_css_class("image-editor-appearance-pages");

    let (background, sync, apply_first_wallpaper) =
        background_card(scale, host, column, window, motion.clone());
    body.append(&background);
    let shadow_reveal: RevealAction = Rc::new(RefCell::new(None));
    let style_reveal: RevealAction = Rc::new(RefCell::new(None));
    let (border, border_sync) = border_disclosure(scale, host);
    body.append(&border);
    let (shadow, shadow_sync) = shadow_disclosure(scale, host, Some(&shadow_reveal));
    body.append(&shadow);
    let (style, style_sync) = style_disclosure(
        scale,
        host,
        Some(apply_first_wallpaper.clone()),
        Some(&style_reveal),
    );
    body.append(&style);
    let (frame, frame_sync) = frame_picker_disclosure(scale, host);
    body.append(&frame);
    let sync = Rc::new(move || {
        sync();
        border_sync();
        shadow_sync();
        style_sync();
        frame_sync();
    });
    // A look opens the cards it changed, so the hand-off from the canvas to
    // the panel is visible without hunting through collapsed rows.
    if let Some(host) = host {
        let reveals = [(style_reveal, 0usize), (shadow_reveal, 1)];
        host.set_look_panel_listener(Rc::new(move |panels| {
            for (reveal, which) in &reveals {
                let open = match which {
                    0 => panels.style,
                    _ => panels.shadow,
                };
                if let Some(set_open) = reveal.borrow().as_ref() {
                    set_open(open);
                }
            }
        }));
    }
    let set_motion: Rc<dyn Fn(bool)> = {
        let sync = sync.clone();
        Rc::new(move |now: bool| {
            motion.set(now);
            sync();
        })
    };
    (body, sync, set_motion)
}

/// The Background card: the fill-source tray and the shared sliders, the
/// Linux panel's opening group. `selection` owns the one ring both here and
/// the catalog carry. The third value picks the catalog's first wallpaper,
/// which is how the Style card gives a glass or stacked preset a backdrop.
fn background_card(
    scale: f64,
    host: Option<&Rc<EditorHost>>,
    column: &GtkBox,
    window: &gtk4::ApplicationWindow,
    motion: Rc<Cell<bool>>,
) -> (GtkBox, Rc<dyn Fn()>, BackdropAction) {
    let section = section_card("Background", scale);

    // "None" clears the fill outright. It is not a fourth source tab, so it
    // sits under the tray on every tab rather than inside it, and it carries
    // the ring exactly while no tile is chosen.
    let none_row = Button::with_label(&t("None"));
    none_row.add_css_class("image-editor-bg-none-row");
    none_row.set_has_frame(false);
    none_row.set_hexpand(true);
    none_row.set_halign(Align::Fill);
    none_row.add_css_class("active-background-option");
    let selection = Selection {
        tiles: Rc::new(RefCell::new(Vec::new())),
        wallpapers: Rc::new(RefCell::new(Vec::new())),
        none: none_row.clone(),
        clear_image: Rc::new(RefCell::new(None)),
        confirmed: Rc::new(RefCell::new(None)),
        confirmed_none: Rc::new(Cell::new(true)),
    };
    let clear_custom: ResetAction = Rc::new(RefCell::new(None));
    none_row.connect_clicked({
        let selection = selection.clone();
        let host = host.cloned();
        let clear_custom = clear_custom.clone();
        let motion = motion.clone();
        move |_| {
            if let Some(clear) = clear_custom.borrow().as_ref() {
                clear();
            }
            selection.clear();
            if let Some(host) = &host {
                host.cancel_background_load();
                host.mutate(|st| {
                    st.begin_history_interaction();
                    st.background.fill = Fill::None;
                    // A frame without a fill is empty canvas in image mode.
                    if !motion.get() {
                        st.background.frame_aspect = None;
                        st.background.frame_size = None;
                    }
                    st.background.changed();
                    st.finish_history_interaction();
                });
            }
        }
    });

    // Fill-source tabs: one source at a time, matching the Linux panel.
    let tabs = GtkBox::new(Orientation::Horizontal, 0);
    tabs.add_css_class("image-editor-bg-tabs");
    tabs.set_hexpand(true);
    tabs.set_homogeneous(true);
    let pages = build_source_pages(scale, &selection, host, &clear_custom, column, window);
    let mut page_tabs: Vec<(&'static str, ToggleButton)> = Vec::new();
    let mut first_tab: Option<ToggleButton> = None;
    for (label, page_name, active) in [
        ("Wallpapers", "wallpapers", true),
        ("Custom", "custom", false),
        ("Image", "image", false),
    ] {
        let tab = source_tab(label);
        if let Some(first) = &first_tab {
            tab.set_group(Some(first));
        } else {
            first_tab = Some(tab.clone());
        }
        tab.set_active(active);
        tab.connect_toggled({
            let pages = pages.clone();
            move |button| {
                if button.is_active() {
                    pages.set_visible_child_name(page_name);
                }
            }
        });
        page_tabs.push((page_name, tab.clone()));
        tabs.append(&tab);
    }
    let page_tabs = Rc::new(page_tabs);
    section.append(&tabs);
    section.append(&none_row);
    section.append(&pages);

    // Padding, blur and noise are shared by every source tab: they sit inside
    // the card, right under the open page, in the Linux panel's row order.
    let options = GtkBox::new(Orientation::Vertical, px(8.0, scale));
    options.add_css_class("image-editor-bg-options");
    let padding = FilledSlider::new(&t("Padding"), 0.0, 80.0, 0.0, 1.0, 0, scale);
    let blur =
        FilledSlider::new(&t("Background blur"), 0.0, 100.0, 0.0, 1.0, 0, scale).with_suffix("%");
    let noise =
        FilledSlider::new(&t("Background noise"), 0.0, 100.0, 0.0, 1.0, 0, scale).with_suffix("%");
    let (begin, end) = transform_interaction(host.cloned());
    for (index, slider) in [&padding, &blur, &noise].into_iter().enumerate() {
        options.append(&slider.widget());
        slider.on_interaction(begin.clone(), end.clone());
        slider.enable_keyboard(10.0);
        if let Some(host) = host {
            let host = host.clone();
            slider.on_change(Rc::new(move |value| {
                host.mutate(|st| {
                    match index {
                        0 => st.background.set_padding(value),
                        1 => st.background.blur = value / 100.0,
                        _ => st.background.noise = value / 100.0,
                    }
                    st.background.changed();
                });
            }));
        }
    }
    section.append(&options);
    let generation = Cell::new(u64::MAX);
    // The fill source the panel last showed, so only a real change moves it.
    let shown: Rc<Cell<Option<FillSource>>> = Rc::new(Cell::new(None));
    let host = host.cloned();
    let sync = {
        let section = section.clone();
        let selection = selection.clone();
        let page_tabs = page_tabs.clone();
        let shown = shown.clone();
        Rc::new(move || {
            let Some(host) = &host else {
                section.set_sensitive(false);
                return;
            };
            section.set_sensitive(host.has_document());
            if generation.replace(host.session_generation.get()) != host.session_generation.get() {
                if let Some(clear) = clear_custom.borrow().as_ref() {
                    clear();
                }
                selection.clear();
                for slider in [&padding, &blur, &noise] {
                    slider.set_value(0.0);
                }
            }
            if let Some((padding_value, blur_value, noise_value)) = host.read(|st| {
                (
                    st.background.padding,
                    st.background.blur,
                    st.background.noise,
                )
            }) {
                padding.set_value(padding_value);
                blur.set_value(blur_value * 100.0);
                noise.set_value(noise_value * 100.0);
            }
            // The fill source follows the document too, so a wallpaper, custom
            // fill or None applied elsewhere (a look, undo, a reopened session)
            // rings its tile and opens its page. Only a change moves the page,
            // so editing a card never yanks the person off the page they chose.
            if host.background_loading() {
                return;
            }
            let source = host.read(|st| {
                let kind = match st.background.fill {
                    Fill::None => 0u8,
                    Fill::Image(_) => 1,
                    Fill::Custom(_) => 2,
                };
                (kind, st.background.wallpaper.clone())
            });
            let Some((kind, wallpaper)) = source else {
                return;
            };
            if shown.replace(Some((kind, wallpaper.clone()))) == Some((kind, wallpaper.clone())) {
                return;
            }
            let page = host
                .read(|st| selection.show_source(&st.background.fill, wallpaper.as_deref()))
                .flatten();
            if let Some(page) = page {
                if let Some((_, tab)) = page_tabs.iter().find(|(name, _)| *name == page) {
                    if !tab.is_active() {
                        tab.set_active(true);
                    }
                }
            }
        }) as Rc<dyn Fn()>
    };
    let apply_first_wallpaper: BackdropAction = {
        let selection = selection.clone();
        Rc::new(move || {
            selection.select_first();
        })
    };
    (section, sync, apply_first_wallpaper)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::state::EditorState;
    use image::{Rgba, RgbaImage};
    use std::sync::Arc;

    fn collect_class(widget: &gtk4::Widget, class: &str, found: &mut Vec<gtk4::Widget>) {
        if widget.has_css_class(class) {
            found.push(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            collect_class(&current, class, found);
            child = current.next_sibling();
        }
    }

    fn collect_labels(widget: &gtk4::Widget, found: &mut Vec<Label>) {
        if let Some(label) = widget.downcast_ref::<Label>() {
            found.push(label.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            collect_labels(&current, found);
            child = current.next_sibling();
        }
    }

    #[test]
    fn a_look_opens_the_cards_it_changed() {
        let Some(()) = crate::test_support::with_gtk(|| {
            fn find_revealer(widget: &gtk4::Widget) -> Option<Revealer> {
                if let Some(revealer) = widget.downcast_ref::<Revealer>() {
                    return Some(revealer.clone());
                }
                let mut child = widget.first_child();
                while let Some(current) = child {
                    if let Some(found) = find_revealer(&current) {
                        return Some(found);
                    }
                    child = current.next_sibling();
                }
                None
            }
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let reveal: RevealAction = Rc::new(RefCell::new(None));
            let (card, _sync) = shadow_disclosure(1.0, Some(&host), Some(&reveal));
            let revealer = find_revealer(card.upcast_ref()).expect("the card reveals");
            assert!(!revealer.reveals_child(), "cards start closed");

            let set_open = reveal
                .borrow()
                .clone()
                .expect("the card hands out its switch");
            set_open(true);
            assert!(revealer.reveals_child(), "the switch opens the card");
            set_open(false);
            assert!(!revealer.reveals_child(), "the switch closes it again");

            let seen: Rc<RefCell<Option<crate::image_editor::annotate::LookPanels>>> =
                Rc::new(RefCell::new(None));
            let captured = seen.clone();
            host.set_look_panel_listener(Rc::new(move |panels| {
                *captured.borrow_mut() = Some(panels);
            }));
            host.announce_look(crate::image_editor::annotate::LookPanels {
                transform: false,
                style: false,
                shadow: true,
            });
            assert_eq!(
                *seen.borrow(),
                Some(crate::image_editor::annotate::LookPanels {
                    transform: false,
                    style: false,
                    shadow: true,
                })
            );
        }) else {
            return;
        };
    }

    #[test]
    fn a_fill_applied_outside_the_panel_rings_the_tile_it_came_from() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let none = Button::new();
            let selection = Selection {
                tiles: Rc::new(RefCell::new(Vec::new())),
                wallpapers: Rc::new(RefCell::new(Vec::new())),
                none: none.clone(),
                clear_image: Rc::new(RefCell::new(None)),
                confirmed: Rc::new(RefCell::new(None)),
                confirmed_none: Rc::new(Cell::new(true)),
            };
            let frost = Button::new();
            let tilt = Button::new();
            selection.tiles.borrow_mut().push(frost.clone());
            selection.tiles.borrow_mut().push(tilt.clone());
            selection
                .wallpapers
                .borrow_mut()
                .push(("wallpaper-001.jpg".to_string(), frost.clone()));
            selection
                .wallpapers
                .borrow_mut()
                .push(("gradient-08.jpg".to_string(), tilt.clone()));

            // What a look leaves behind: the wallpaper's pixels under a fill
            // the panel never picked.
            let fill = Fill::Image(Arc::new(RgbaImage::new(8, 8)));
            assert_eq!(
                selection.show_source(&fill, Some("gradient-08.jpg")),
                Some("wallpapers")
            );
            assert!(tilt.has_css_class("active-background-option"));
            assert!(!frost.has_css_class("active-background-option"));
            assert!(!none.has_css_class("active-background-option"));

            // A custom fill opens its own page and rings nothing.
            let custom: crate::video_editor::background::FillPainter = Rc::new(|_, _, _| {});
            assert_eq!(
                selection.show_source(&Fill::Custom(custom), None),
                Some("custom")
            );
            assert!(!tilt.has_css_class("active-background-option"));

            // No fill hands the ring back to the None row.
            assert_eq!(selection.show_source(&Fill::None, None), None);
            assert!(none.has_css_class("active-background-option"));
            assert!(!tilt.has_css_class("active-background-option"));
        }) else {
            return;
        };
    }

    #[test]
    fn shadow_controls_follow_document_and_undo() {
        let Some(()) = crate::test_support::with_gtk(|| {
            type RefreshHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
            let refresh: RefreshHook = Rc::new(RefCell::new(None));
            let host = EditorHost::new(
                {
                    let refresh = refresh.clone();
                    Rc::new(move || {
                        if let Some(refresh) = refresh.borrow().as_ref() {
                            refresh();
                        }
                    })
                },
                Rc::new(|_| {}),
                Rc::new(|| (0.0, 0.0)),
            );
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let (section, sync) = shadow_disclosure(1.0, Some(&host), None);
            *refresh.borrow_mut() = Some(sync.clone());
            sync();
            let mut buttons = Vec::new();
            collect_class(
                section.upcast_ref(),
                "image-editor-preset-pill",
                &mut buttons,
            );
            assert_eq!(buttons.len(), 4);
            let spread = buttons[1].clone().downcast::<ToggleButton>().unwrap();
            let adaptive = buttons[3].clone().downcast::<ToggleButton>().unwrap();
            spread.set_active(true);
            assert_eq!(
                host.read(|st| st.scene_shadow.preset),
                Some(MotionSceneShadowPreset::Spread)
            );
            assert!(spread.is_active());
            adaptive.set_active(true);
            assert_eq!(
                host.read(|st| st.scene_shadow.preset),
                Some(MotionSceneShadowPreset::Adaptive)
            );
            assert!(adaptive.is_active());
            host.undo();
            assert!(spread.is_active());
            assert_eq!(
                host.read(|st| st.scene_shadow.preset),
                Some(MotionSceneShadowPreset::Spread)
            );
            host.redo();
            assert!(adaptive.is_active());
        }) else {
            return;
        };
    }

    #[test]
    fn shadow_slider_and_light_pad_commit_grouped_edits() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let (section, sync) = shadow_disclosure(1.0, Some(&host), None);
            sync();
            let mut sliders = Vec::new();
            let mut pads = Vec::new();
            collect_class(
                section.upcast_ref(),
                "recording-editor-fill-slider",
                &mut sliders,
            );
            collect_class(section.upcast_ref(), "image-editor-light-pad", &mut pads);
            assert_eq!(sliders.len(), 1);
            assert_eq!(pads.len(), 1);
            let controller = |widget: &gtk4::Widget, type_name: &str| {
                let controllers = widget.observe_controllers();
                (0..controllers.n_items())
                    .map(|index| controllers.item(index).unwrap())
                    .find(|object| object.type_().name() == type_name)
                    .unwrap()
            };
            let slider = controller(&sliders[0], "GtkGestureDrag")
                .downcast::<GestureDrag>()
                .unwrap();
            slider.emit_by_name::<()>("drag-begin", &[&0.25_f64, &0.0_f64]);
            slider.emit_by_name::<()>("drag-end", &[&0.0_f64, &0.0_f64]);
            assert_eq!(host.read(|state| state.scene_shadow.opacity), Some(0.25));
            assert!(host.read(|state| state.can_undo()).unwrap());
            host.undo();
            assert_eq!(host.read(|state| state.scene_shadow.opacity), Some(1.0));
            host.redo();
            assert_eq!(host.read(|state| state.scene_shadow.opacity), Some(0.25));

            let light = controller(&pads[0], "GtkGestureClick")
                .downcast::<GestureClick>()
                .unwrap();
            light.emit_by_name::<()>("pressed", &[&1_i32, &0.25_f64, &0.25_f64]);
            light.emit_by_name::<()>("pressed", &[&1_i32, &0.75_f64, &0.75_f64]);
            light.emit_by_name::<()>("released", &[&1_i32, &0.75_f64, &0.75_f64]);
            let position = host.read(|state| state.scene_shadow.light).unwrap();
            assert_ne!(position, (0.65, 0.65));
            host.undo();
            assert_eq!(
                host.read(|state| state.scene_shadow.light),
                Some((0.65, 0.65))
            );
            assert_eq!(host.read(|state| state.scene_shadow.opacity), Some(0.25));
            host.redo();
            assert_eq!(host.read(|state| state.scene_shadow.light), Some(position));
        }) else {
            return;
        };
    }

    #[test]
    fn style_tiles_follow_the_shared_presets_and_document_history() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let (section, sync) = style_disclosure(1.0, Some(&host), None, None);
            sync();
            let mut buttons = Vec::new();
            collect_class(
                section.upcast_ref(),
                "image-editor-frame-tile",
                &mut buttons,
            );
            assert_eq!(buttons.len(), FrameStyle::ALL.len());
            assert!(buttons[0].has_css_class("selected-style"));
            for (button, style) in buttons.iter().zip(FrameStyle::ALL) {
                button.clone().downcast::<Button>().unwrap().emit_clicked();
                sync();
                assert_eq!(host.read(|st| st.background.frame_style), Some(style));
                assert!(button.has_css_class("selected-style"));
                assert_eq!(
                    buttons
                        .iter()
                        .filter(|tile| tile.has_css_class("selected-style"))
                        .count(),
                    1
                );
            }
            host.undo();
            sync();
            assert!(buttons[10].has_css_class("selected-style"));
        }) else {
            return;
        };
    }

    #[test]
    fn style_swatches_are_drawn_from_the_applied_presets() {
        let render = |style| {
            let mut surface =
                gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 56, 44).unwrap();
            {
                let context = CairoContext::new(&surface).unwrap();
                paint_style_swatch(&context, 56.0, 44.0, style);
            }
            surface.flush();
            let bytes = surface.data().unwrap().to_vec();
            bytes
        };
        let clean = render(FrameStyle::Default);
        for style in FrameStyle::ALL.into_iter().skip(1) {
            assert_ne!(
                render(style),
                clean,
                "{style:?} needs a representative swatch"
            );
        }
    }

    #[test]
    fn transform_reset_is_a_compact_secondary_action() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            let mut state = EditorState::new(RgbaImage::new(100, 80));
            state.static_image_transform.yaw = 12.0;
            *host.editor.borrow_mut() = Some(state);
            let (section, sync) = transform_disclosure(1.0, Some(&host), None);
            sync();
            let mut buttons = Vec::new();
            collect_class(
                section.upcast_ref(),
                "image-editor-transform-reset",
                &mut buttons,
            );
            assert_eq!(buttons.len(), 1);
            let reset = buttons[0].clone().downcast::<Button>().unwrap();
            assert_eq!(reset.halign(), Align::End);
            assert!(reset.is_sensitive());
            reset.emit_clicked();
            sync();
            assert!(!reset.is_sensitive());
            assert!(host
                .read(|st| st.static_image_transform.is_identity())
                .unwrap());
        }) else {
            return;
        };
    }

    #[test]
    fn frame_tiles_update_dimensions_reset_and_follow_new_documents() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            let mut document =
                EditorState::new(RgbaImage::from_pixel(100, 80, Rgba([240, 0, 0, 255])));
            document.background.fill = Fill::Image(Arc::new(RgbaImage::from_pixel(
                1,
                1,
                Rgba([0, 0, 255, 255]),
            )));
            document.background.padding = 40.0;
            *host.editor.borrow_mut() = Some(document);
            let (section, sync) =
                frame_disclosure(1.0, Some(&host), None, Rc::new(Cell::new(false)), None);
            sync();
            let mut tiles = Vec::new();
            let mut entries = Vec::new();
            collect_class(section.upcast_ref(), "image-editor-frame-tile", &mut tiles);
            collect_class(section.upcast_ref(), "image-editor-dim-entry", &mut entries);
            let square = tiles[4].clone().downcast::<Button>().unwrap();
            let width = entries[0].clone().downcast::<Entry>().unwrap();
            let height = entries[1].clone().downcast::<Entry>().unwrap();
            assert_eq!(
                (width.text().as_str(), height.text().as_str()),
                ("120", "100")
            );

            square.emit_clicked();
            sync();
            assert_eq!(
                host.read(|st| st.background.frame_aspect),
                Some(Some(FrameRatio::new(1, 1)))
            );
            assert_eq!(
                (width.text().as_str(), height.text().as_str()),
                ("120", "120")
            );

            square.emit_clicked();
            sync();
            assert_eq!(host.read(|st| st.background.frame_aspect), Some(None));
            assert_eq!(
                (width.text().as_str(), height.text().as_str()),
                ("120", "100")
            );

            square.emit_clicked();
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(60, 40)));
            host.session_generation
                .set(host.session_generation.get() + 1);
            sync();
            assert_eq!(
                (width.text().as_str(), height.text().as_str()),
                ("60", "40")
            );
            square.emit_clicked();
            assert_eq!(
                host.read(|st| st.background.frame_aspect),
                Some(Some(FrameRatio::new(1, 1)))
            );
        }) else {
            eprintln!("skipping: GTK unavailable");
            return;
        };
    }

    #[test]
    fn every_frame_tile_exports_its_labeled_ratio_with_or_without_a_fill() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::from_pixel(
                101,
                61,
                Rgba([240, 0, 0, 255]),
            )));
            let (section, sync) =
                frame_disclosure(1.0, Some(&host), None, Rc::new(Cell::new(false)), None);
            sync();
            let mut tiles = Vec::new();
            let mut entries = Vec::new();
            collect_class(section.upcast_ref(), "image-editor-frame-tile", &mut tiles);
            collect_class(section.upcast_ref(), "image-editor-dim-entry", &mut entries);
            let width = entries[0].clone().downcast::<Entry>().unwrap();
            let height = entries[1].clone().downcast::<Entry>().unwrap();
            let presets: Vec<_> = FRAME_RATIOS
                .iter()
                .map(|(label, ratio, _)| (*label, *ratio))
                .chain(SOCIAL_SECTIONS.iter().flat_map(|(_, items)| {
                    items.iter().map(|(_, ratio, label, _)| (*label, *ratio))
                }))
                .collect();
            assert_eq!(tiles.len(), presets.len());
            for fill in [false, true] {
                host.mutate(|st| {
                    st.background.fill = if fill {
                        Fill::Image(Arc::new(RgbaImage::from_pixel(
                            1,
                            1,
                            Rgba([0, 0, 255, 255]),
                        )))
                    } else {
                        Fill::None
                    };
                    st.background.padding = 1.0;
                });
                for (tile, (label, ratio)) in tiles.iter().zip(&presets) {
                    let (a, b) = label.split_once(':').unwrap();
                    assert_eq!(
                        (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap()),
                        (ratio.width, ratio.height)
                    );
                    tile.clone().downcast::<Button>().unwrap().emit_clicked();
                    sync();
                    host.read(|st| {
                        assert_eq!(st.background.frame_aspect, Some(*ratio));
                        let image = st.to_export_image().unwrap();
                        assert_eq!(
                            u64::from(image.width()) * u64::from(ratio.height),
                            u64::from(image.height()) * u64::from(ratio.width),
                            "{label}"
                        );
                        assert_eq!(width.text().as_str(), image.width().to_string());
                        assert_eq!(height.text().as_str(), image.height().to_string());
                        // A platform preset exports at its own pixels.
                        if let Some(size) = st.background.frame_size {
                            assert_eq!(image.dimensions(), size, "{label}");
                            return;
                        }
                        let layout = st.background.layout(101, 61);
                        assert_eq!(
                            *image
                                .get_pixel(layout.image_x as u32 + 50, layout.image_y as u32 + 30),
                            Rgba([240, 0, 0, 255])
                        );
                    })
                    .unwrap();
                }
            }
        }) else {
            return;
        };
    }

    #[test]
    fn frame_sizes_ask_for_a_background_in_image_mode_only() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = test_host();
            let motion = Rc::new(Cell::new(false));
            let (section, sync) = frame_disclosure(1.0, Some(&host), None, motion.clone(), None);
            sync();
            let mut labels = Vec::new();
            collect_labels(section.upcast_ref(), &mut labels);
            let notice = labels
                .into_iter()
                .find(|label| label.text().starts_with("Frame sizes need a background"))
                .expect("the frame panel carries the background notice");
            let container = notice.parent().expect("the notice sits in its own row");
            assert!(container.is_visible(), "image mode asks for a fill");
            motion.set(true);
            sync();
            assert!(!container.is_visible(), "motion frames its own backdrop");
        }) else {
            return;
        };
    }

    #[test]
    fn social_frame_presets_match_supported_formats() {
        let actual: Vec<_> = SOCIAL_SECTIONS
            .iter()
            .flat_map(|(group, tiles)| {
                tiles
                    .iter()
                    .map(move |(name, ratio, _, _)| (*group, *name, *ratio))
            })
            .collect();
        assert_eq!(
            actual,
            vec![
                ("Instagram", "Post", FrameRatio::new(1, 1)),
                ("Instagram", "Portrait", FrameRatio::new(4, 5)),
                ("Instagram", "Story", FrameRatio::new(9, 16)),
                ("Twitter", "Tweet", FrameRatio::new(16, 9)),
                ("Twitter", "Cover", FrameRatio::new(3, 1)),
                ("YouTube", "Banner", FrameRatio::new(16, 9)),
                ("YouTube", "Thumbnail", FrameRatio::new(16, 9)),
                ("YouTube", "Video", FrameRatio::new(16, 9)),
                ("Pinterest", "Long", FrameRatio::new(10, 21)),
                ("Pinterest", "Optimal", FrameRatio::new(2, 3)),
                ("Pinterest", "Square", FrameRatio::new(1, 1)),
            ]
        );
    }

    #[test]
    fn wallpaper_selection_is_immediate_and_can_restore_previous_selection() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let selection = Selection {
                tiles: Rc::new(RefCell::new(Vec::new())),
                wallpapers: Rc::new(RefCell::new(Vec::new())),
                none: Button::new(),
                clear_image: Rc::new(RefCell::new(None)),
                confirmed: Rc::new(RefCell::new(None)),
                confirmed_none: Rc::new(Cell::new(true)),
            };
            selection.none.add_css_class("active-background-option");
            let clear_custom = Rc::new(RefCell::new(None));
            let tile = wallpaper_tile(
                1.0,
                std::path::Path::new("missing-thumb-wallpaper.jpg"),
                &selection,
                Some(&host),
                &clear_custom,
            );
            selection.tiles.borrow_mut().push(tile.clone());
            tile.emit_clicked();
            assert!(tile.has_css_class("active-background-option"));
            assert!(!selection.none.has_css_class("active-background-option"));
            assert!(host.background_loading());
            host.cancel_background_load();
            selection.restore();
            assert!(!host.background_loading());
            assert!(!tile.has_css_class("active-background-option"));
            assert!(selection.none.has_css_class("active-background-option"));
            assert!(matches!(
                host.read(|st| st.background.fill.clone()),
                Some(Fill::None)
            ));
        }) else {
            return;
        };
    }

    fn test_host() -> Rc<EditorHost> {
        let host = EditorHost::new(Rc::new(|| {}), Rc::new(|_| {}), Rc::new(|| (0.0, 0.0)));
        *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
        host
    }

    fn frame_tile_buttons(card: &GtkBox) -> Vec<Button> {
        let mut found = Vec::new();
        collect_class(
            card.upcast_ref::<gtk4::Widget>(),
            "image-editor-frame-tile",
            &mut found,
        );
        found
            .into_iter()
            .filter_map(|widget| widget.downcast::<Button>().ok())
            .collect()
    }

    #[test]
    fn glass_and_stacked_styles_ask_for_a_backdrop_only_over_an_empty_fill() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = test_host();
            let asks = Rc::new(Cell::new(0));
            let backdrop = {
                let asks = asks.clone();
                let host = host.clone();
                Rc::new(move || {
                    asks.set(asks.get() + 1);
                    host.mutate(|st| {
                        st.background
                            .set_fill(Fill::Image(Arc::new(RgbaImage::new(4, 4))));
                    });
                })
            };
            let (card, _sync) = style_disclosure(1.0, Some(&host), Some(backdrop), None);
            let buttons = frame_tile_buttons(&card);
            assert_eq!(buttons.len(), FrameStyle::ALL.len());
            let press = |style: FrameStyle| {
                let index = FrameStyle::ALL
                    .iter()
                    .position(|candidate| *candidate == style)
                    .expect("style is in ALL");
                buttons[index].emit_clicked();
            };

            press(FrameStyle::Liquid);
            assert_eq!(asks.get(), 1, "a glass style over no fill asks once");

            press(FrameStyle::Stack);
            assert_eq!(asks.get(), 1, "the fill the first style added stands");

            host.mutate(|st| st.background.fill = Fill::None);
            press(FrameStyle::Card);
            assert_eq!(asks.get(), 1, "a flat style stands on its own");

            press(FrameStyle::Retro);
            assert_eq!(asks.get(), 2, "a stacked style over no fill asks again");
        }) else {
            return;
        };
    }

    #[test]
    fn the_backdrop_action_picks_the_catalogs_first_tile() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let host = test_host();
            let selection = Selection {
                tiles: Rc::new(RefCell::new(Vec::new())),
                wallpapers: Rc::new(RefCell::new(Vec::new())),
                none: Button::new(),
                clear_image: Rc::new(RefCell::new(None)),
                confirmed: Rc::new(RefCell::new(None)),
                confirmed_none: Rc::new(Cell::new(true)),
            };
            selection.none.add_css_class("active-background-option");
            let clear_custom: ResetAction = Rc::new(RefCell::new(None));
            let first = wallpaper_tile(
                1.0,
                std::path::Path::new("missing-thumb-wallpaper-001.jpg"),
                &selection,
                Some(&host),
                &clear_custom,
            );
            let second = wallpaper_tile(
                1.0,
                std::path::Path::new("missing-thumb-wallpaper-002.jpg"),
                &selection,
                Some(&host),
                &clear_custom,
            );
            selection
                .tiles
                .borrow_mut()
                .extend([first.clone(), second.clone()]);

            assert!(selection.select_first());
            assert!(first.has_css_class("active-background-option"));
            assert!(!second.has_css_class("active-background-option"));
            assert!(host.background_loading(), "the tile loads its image");
            host.cancel_background_load();

            let empty = Selection {
                tiles: Rc::new(RefCell::new(Vec::new())),
                wallpapers: Rc::new(RefCell::new(Vec::new())),
                none: Button::new(),
                clear_image: Rc::new(RefCell::new(None)),
                confirmed: Rc::new(RefCell::new(None)),
                confirmed_none: Rc::new(Cell::new(true)),
            };
            assert!(!empty.select_first(), "an empty catalog chooses nothing");
        }) else {
            return;
        };
    }

    #[test]
    fn studio_groups_carry_a_badge_and_free_ones_do_not() {
        let Some(()) = crate::test_support::with_gtk(|| {
            let count = |widget: &gtk4::Widget| {
                let mut found = Vec::new();
                collect_class(widget, "image-editor-studio-badge", &mut found);
                found.len()
            };
            let body = GtkBox::new(Orientation::Vertical, 0);
            let studio = disclosure_row_with_badge("Style", &body, 1.0, true, None);
            assert_eq!(count(studio.upcast_ref()), 1);
            let body = GtkBox::new(Orientation::Vertical, 0);
            let free = disclosure_row("Frame", &body, 1.0, None);
            assert_eq!(count(free.upcast_ref()), 0);
            let (shadow, _) = shadow_disclosure(1.0, None, None);
            assert_eq!(count(shadow.upcast_ref()), 1);
            let background = section_card("Background", 1.0);
            assert_eq!(count(background.upcast_ref()), 0);
        }) else {
            return;
        };
    }

    #[test]
    fn pad_value_maps_the_inset_edges_to_the_extremes() {
        let margin = marker_margin(152.0, 152.0);
        let size = 152.0;
        assert_eq!(pad_value(0.0, size, margin), -1.0);
        assert_eq!(pad_value(size, size, margin), 1.0);
        assert!(pad_value(size * 0.5, size, margin).abs() < 1e-9);
        assert_eq!(
            pad_value(10.0, 30.0, 19.0),
            0.0,
            "a pad too small for its inset has no span"
        );
    }
}
