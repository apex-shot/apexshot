//! Motion's left sidebar: the video editor's layer hierarchy.
//!
//! Enter and Exit bookend the hierarchy and open their galleries in the right
//! sidebar. Motions sit between them with their start times; choosing one
//! replaces the hierarchy with that clip's settings page, which keeps the
//! close and delete actions at the top like the video editor's clip scope.

use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use gtk4::{prelude::*, Align, Box as GtkBox, Button, DrawingArea, Image, Label, Orientation};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::capture::editor::window::icon_names;
use crate::i18n::{t, tfmt};
use crate::recording::editor::model::{MotionEdgeAnimation, MotionState};

use super::super::super::motion_timeline::format_clock;
use super::super::appearance_tabs::panel_line_icon;
use super::super::{confirm_delete_motion, MotionSession};
use super::camera::{self, Camera, Stage};
use super::Redraw;

/// One motion row in the hierarchy: its time and whether it is dimmed/selected.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::capture::editor::window) struct MotionRowEntry {
    pub(in crate::capture::editor::window) start: f64,
    pub(in crate::capture::editor::window) disabled: bool,
    pub(in crate::capture::editor::window) selected: bool,
}

/// The complete refresh payload for the hierarchy sidebar.
pub(in crate::capture::editor::window) struct MotionHierarchySummary {
    pub(in crate::capture::editor::window) enter_effect: MotionEdgeAnimation,
    pub(in crate::capture::editor::window) exit_effect: MotionEdgeAnimation,
    pub(in crate::capture::editor::window) enter_label: String,
    pub(in crate::capture::editor::window) exit_label: String,
    pub(in crate::capture::editor::window) rows: Vec<MotionRowEntry>,
}

#[derive(Clone)]
pub(in crate::capture::editor::window) struct MotionHierarchy {
    pub(in crate::capture::editor::window) root: GtkBox,
    main_page: GtkBox,
    detail_page: GtkBox,
    enter_btn: Button,
    enter_detail: Label,
    enter_icon: DrawingArea,
    enter_effect: Rc<Cell<MotionEdgeAnimation>>,
    exit_btn: Button,
    exit_detail: Label,
    exit_icon: DrawingArea,
    exit_effect: Rc<Cell<MotionEdgeAnimation>>,
    motions_detail: Label,
    motions_chevron: Image,
    motions_children: GtkBox,
    motions_footer: GtkBox,
    detail_close: Button,
    detail_delete: Button,
    detail_body: GtkBox,
    expanded: Rc<Cell<bool>>,
    detail_open: Rc<Cell<bool>>,
    last_rows: Rc<RefCell<Option<Vec<MotionRowEntry>>>>,
    open_callback: Rc<RefCell<Option<Rc<dyn Fn(usize)>>>>,
}

fn layer_row(icon: DrawingArea, name: &str, detail: &str) -> (Button, GtkBox) {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("editor-motion-layer-row");
    button.set_tooltip_text(Some(name));
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_hexpand(true);
    row.append(&icon);
    let label = Label::new(Some(name));
    label.set_hexpand(true);
    label.set_halign(Align::Fill);
    label.set_xalign(0.0);
    label.set_max_width_chars(1);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&label);
    let detail = Label::new(Some(detail));
    detail.add_css_class("editor-motion-layer-detail");
    detail.set_xalign(1.0);
    detail.set_single_line_mode(true);
    detail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&detail);
    button.set_child(Some(&row));
    (button, row)
}

fn motion_row_icon() -> DrawingArea {
    let area = panel_line_icon(|cr| {
        use std::f64::consts::TAU;
        cr.arc(3.5, 14.5, 2.0, 0.0, TAU);
        cr.new_sub_path();
        cr.arc(14.5, 3.5, 2.0, 0.0, TAU);
        cr.new_sub_path();
        cr.move_to(4.5, 13.0);
        cr.curve_to(7.0, 13.0, 11.0, 5.0, 13.5, 5.0);
    });
    area.set_content_width(ui_px(16.0));
    area.set_content_height(ui_px(16.0));
    area
}

fn layout_row_icon() -> DrawingArea {
    let area = panel_line_icon(|cr| {
        cr.move_to(1.5, 6.0);
        cr.line_to(9.0, 2.0);
        cr.line_to(16.5, 6.0);
        cr.line_to(9.0, 10.0);
        cr.close_path();
        for y in [9.0, 12.0] {
            cr.move_to(1.5, y);
            cr.line_to(9.0, y + 4.0);
            cr.line_to(16.5, y);
        }
    });
    area.set_content_width(ui_px(16.0));
    area.set_content_height(ui_px(16.0));
    area
}

/// Enter/Exit row icon: the chosen edge animation's own gallery glyph, or the
/// plain enter/exit frame arrow while the animation is None.
fn edge_row_icon(exit: bool, effect: Rc<Cell<MotionEdgeAnimation>>) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(16.0));
    area.set_content_height(ui_px(16.0));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, cr, width, height| {
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));
        let color = widget.color();
        let effect = effect.get();
        if effect != MotionEdgeAnimation::None {
            camera::paint_effect_glyph(cr, effect, w, h, color);
            return;
        }
        use gtk4::cairo::{LineCap, LineJoin};
        let (edge, lip, tail, tip) = if exit {
            (16.0, 10.5, 1.5, 11.5)
        } else {
            (2.0, 7.5, 6.5, 16.5)
        };
        let _ = cr.save();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.set_line_cap(LineCap::Round);
        cr.set_line_join(LineJoin::Round);
        cr.set_line_width(ui_px_f(1.5));
        let scale = (w.min(h) / 18.0).max(0.1);
        cr.scale(scale, scale);
        cr.move_to(lip, 2.5);
        cr.line_to(edge, 2.5);
        cr.line_to(edge, 15.5);
        cr.line_to(lip, 15.5);
        cr.move_to(tail, 9.0);
        cr.line_to(tip, 9.0);
        cr.move_to(tip - 3.5, 5.5);
        cr.line_to(tip, 9.0);
        cr.line_to(tip - 3.5, 12.5);
        let _ = cr.stroke();
        let _ = cr.restore();
    });
    area
}

impl MotionHierarchy {
    pub(in crate::capture::editor::window) fn new() -> Self {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("editor-motion-hierarchy");
        root.set_hexpand(true);

        let main_page = GtkBox::new(Orientation::Vertical, 2);
        main_page.set_hexpand(true);
        main_page.add_css_class("editor-motion-layer-list");

        let enter_effect = Rc::new(Cell::new(MotionEdgeAnimation::None));
        let exit_effect = Rc::new(Cell::new(MotionEdgeAnimation::None));
        let enter_icon = edge_row_icon(false, enter_effect.clone());
        let exit_icon = edge_row_icon(true, exit_effect.clone());
        let (enter_btn, _) = layer_row(enter_icon.clone(), &t("Enter"), &t("None"));
        let enter_detail = enter_btn
            .child()
            .and_then(|widget| widget.downcast::<GtkBox>().ok())
            .and_then(|row| row.last_child())
            .and_then(|widget| widget.downcast::<Label>().ok())
            .expect("enter row has its detail label");
        let (exit_btn, _) = layer_row(exit_icon.clone(), &t("Exit"), &t("None"));
        let exit_detail = exit_btn
            .child()
            .and_then(|widget| widget.downcast::<GtkBox>().ok())
            .and_then(|row| row.last_child())
            .and_then(|widget| widget.downcast::<Label>().ok())
            .expect("exit row has its detail label");

        let (motions_btn, motions_row) = layer_row(motion_row_icon(), &t("Motions"), &t("0 clips"));
        motions_btn.add_css_class("editor-motion-layer-group");
        let motions_detail = motions_row
            .last_child()
            .and_then(|widget| widget.downcast::<Label>().ok())
            .expect("motions heading has its count label");
        let motions_chevron = Image::from_icon_name(icon_names::CHEVRON_DOWN_REGULAR);
        motions_chevron.set_pixel_size(ui_px(12.0));
        motions_row.append(&motions_chevron);

        let motions_children = GtkBox::new(Orientation::Vertical, 0);
        motions_children.add_css_class("editor-motion-layer-children");
        let motions_footer = GtkBox::new(Orientation::Vertical, 0);
        motions_footer.set_hexpand(true);

        let expanded = Rc::new(Cell::new(true));
        motions_btn.connect_clicked({
            let children = motions_children.clone();
            let chevron = motions_chevron.clone();
            let expanded = expanded.clone();
            move |_| {
                let show = !expanded.get();
                expanded.set(show);
                children.set_visible(show);
                chevron.set_icon_name(Some(if show {
                    icon_names::CHEVRON_DOWN_REGULAR
                } else {
                    icon_names::CHEVRON_RIGHT_REGULAR
                }));
            }
        });

        main_page.append(&enter_btn);
        main_page.append(&motions_btn);
        main_page.append(&motions_children);
        main_page.append(&motions_footer);
        main_page.append(&exit_btn);

        let detail_page = GtkBox::new(Orientation::Vertical, 8);
        detail_page.set_hexpand(true);
        detail_page.set_visible(false);
        let header = gtk4::CenterBox::new();
        header.add_css_class("editor-motion-layer-heading");
        let detail_close = Button::from_icon_name("window-close-symbolic");
        detail_close.set_tooltip_text(Some(&t("Back to motions")));
        let detail_title = Label::new(Some(&t("Motion Settings")));
        detail_title.set_halign(Align::Center);
        detail_title.set_xalign(0.5);
        detail_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let detail_delete = Button::from_icon_name(icon_names::custom::USER_TRASH_SYMBOLIC);
        detail_delete.add_css_class("editor-motion-layer-delete");
        detail_delete.set_tooltip_text(Some(&t("Delete motion clip")));
        header.set_start_widget(Some(&detail_close));
        header.set_center_widget(Some(&detail_title));
        header.set_end_widget(Some(&detail_delete));
        let detail_body = GtkBox::new(Orientation::Vertical, 10);
        detail_body.set_hexpand(true);
        detail_page.append(&header);
        detail_page.append(&detail_body);

        root.append(&main_page);
        root.append(&detail_page);

        Self {
            root,
            main_page,
            detail_page,
            enter_btn,
            enter_detail,
            enter_icon,
            enter_effect,
            exit_btn,
            exit_detail,
            exit_icon,
            exit_effect,
            motions_detail,
            motions_chevron,
            motions_children,
            motions_footer,
            detail_close,
            detail_delete,
            detail_body,
            expanded,
            detail_open: Rc::new(Cell::new(false)),
            last_rows: Rc::new(RefCell::new(None)),
            open_callback: Rc::new(RefCell::new(None)),
        }
    }

    pub(in crate::capture::editor::window) fn append_motion_action(
        &self,
        widget: &impl IsA<gtk4::Widget>,
    ) {
        self.motions_footer.append(widget);
    }

    pub(in crate::capture::editor::window) fn append_main(&self, widget: &impl IsA<gtk4::Widget>) {
        self.main_page.append(widget);
    }

    pub(in crate::capture::editor::window) fn append_detail(
        &self,
        widget: &impl IsA<gtk4::Widget>,
    ) {
        self.detail_body.append(widget);
    }

    pub(in crate::capture::editor::window) fn prepend_detail(
        &self,
        widget: &impl IsA<gtk4::Widget>,
    ) {
        self.detail_body.prepend(widget);
    }

    pub(in crate::capture::editor::window) fn open_detail(&self) {
        self.detail_open.set(true);
    }

    pub(in crate::capture::editor::window) fn close_detail(&self) {
        self.detail_open.set(false);
    }

    pub(in crate::capture::editor::window) fn sync(&self, summary: &MotionHierarchySummary) {
        let segments = &summary.rows;
        self.enter_detail.set_label(&summary.enter_label);
        self.exit_detail.set_label(&summary.exit_label);
        if self.enter_effect.replace(summary.enter_effect) != summary.enter_effect {
            self.enter_icon.queue_draw();
        }
        if self.exit_effect.replace(summary.exit_effect) != summary.exit_effect {
            self.exit_icon.queue_draw();
        }
        self.motions_detail.set_label(&match segments.len() {
            1 => t("1 clip"),
            count => {
                let count = count.to_string();
                tfmt("{count} clips", &[("count", &count)])
            }
        });
        self.motions_footer.set_visible(segments.is_empty());
        let open = self.detail_open.get();
        self.main_page.set_visible(!open);
        self.detail_page.set_visible(open);
        self.motions_children.set_visible(self.expanded.get());
        self.motions_chevron
            .set_icon_name(Some(if self.expanded.get() {
                icon_names::CHEVRON_DOWN_REGULAR
            } else {
                icon_names::CHEVRON_RIGHT_REGULAR
            }));

        let entries = segments.to_vec();
        if self.last_rows.borrow().as_ref() == Some(&entries) {
            return;
        }
        while let Some(child) = self.motions_children.first_child() {
            self.motions_children.remove(&child);
        }
        for (index, entry) in segments.iter().enumerate() {
            let (button, _) = layer_row(
                layout_row_icon(),
                &format!("{} {}", t("Motion"), index + 1),
                &format_clock(entry.start),
            );
            if entry.disabled {
                button.add_css_class("editor-motion-layer-row-disabled");
            }
            if entry.selected {
                button.add_css_class("editor-motion-layer-row-selected");
            }
            button.connect_clicked({
                let owner = self.open_callback.borrow().clone();
                move |_| {
                    if let Some(open) = owner.as_ref() {
                        open(index);
                    }
                }
            });
            self.motions_children.append(&button);
        }
        self.last_rows.replace(Some(entries));
    }
}

pub(super) fn install(
    parts: &super::super::MotionModeParts,
    session: &MotionSession,
    redraw: Redraw,
    camera_ctl: Rc<Camera>,
) {
    let hierarchy = &parts.transform.hierarchy;

    hierarchy.enter_btn.connect_clicked({
        let camera = camera_ctl.clone();
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        move |_| camera.switch_stage(Stage::Enter, &runtime, &redraw)
    });
    hierarchy.exit_btn.connect_clicked({
        let camera = camera_ctl.clone();
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        move |_| camera.switch_stage(Stage::Exit, &runtime, &redraw)
    });
    hierarchy.detail_close.connect_clicked({
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        let detail_open = hierarchy.detail_open.clone();
        move |_| {
            let mut runtime = runtime.borrow_mut();
            runtime.motion.selected = None;
            runtime.motion.selected_text = None;
            detail_open.set(false);
            drop(runtime);
            redraw();
        }
    });
    hierarchy.detail_delete.connect_clicked({
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        let detail_open = hierarchy.detail_open.clone();
        let overlay = parts.shell.confirm_overlay.clone();
        move |_| {
            let selected = runtime.borrow().motion.selected;
            if selected.is_none() {
                return;
            }
            let runtime = runtime.clone();
            let redraw = redraw.clone();
            let detail_open = detail_open.clone();
            confirm_delete_motion(
                &overlay,
                Rc::new(move || {
                    let mut runtime = runtime.borrow_mut();
                    if runtime.motion.selected != selected {
                        return;
                    }
                    runtime.begin_motion_command();
                    runtime.motion.remove_selected();
                    runtime.motion.selected = None;
                    runtime.motion.selected_text = None;
                    detail_open.set(false);
                    drop(runtime);
                    redraw();
                }),
            );
        }
    });

    let open: Rc<dyn Fn(usize)> = {
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        let detail_open = hierarchy.detail_open.clone();
        Rc::new(move |index| {
            let mut runtime = runtime.borrow_mut();
            camera::select_clip(&mut runtime, index);
            detail_open.set(true);
            drop(runtime);
            redraw();
        })
    };
    *hierarchy.open_callback.borrow_mut() = Some(open);
}

/// The summary labels, icons and row data for one hierarchy refresh.
pub(super) fn summarize(motion: &MotionState) -> MotionHierarchySummary {
    MotionHierarchySummary {
        enter_effect: motion.enter_animation,
        exit_effect: motion.exit_animation,
        enter_label: camera::edge_label(motion.enter_animation),
        exit_label: camera::edge_label(motion.exit_animation),
        rows: motion
            .segments
            .iter()
            .enumerate()
            .map(|(index, segment)| MotionRowEntry {
                start: segment.start,
                disabled: segment.is_disabled,
                selected: motion.selected == Some(index),
            })
            .collect(),
    }
}
