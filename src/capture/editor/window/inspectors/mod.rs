//! Editor right-inspector shell and tool-panel owners (PR 10.11).
//!
//! Child modules own per-tool panel assembly. This facade keeps the stack,
//! tabs, and sidebar action chrome and remains the only setup-facing entry.

mod number;
mod obfuscate;
mod select;
mod shell;
mod stroke;
mod text;

use gtk4::{
    prelude::*, Box as GtkBox, Button, Label, Orientation, PolicyType, ScrolledWindow, Stack,
};

use super::motion_mode::appearance_tabs::panel_line_icon;
use crate::i18n::t;

use number::{build_number_inspector, NumberInspectorInputs};
use obfuscate::{build_obfuscate_inspector, ObfuscateInspectorInputs};
use select::{build_select_inspector, SelectInspectorInputs};
use stroke::{
    build_arrow_inspector, build_highlighter_inspector, build_line_inspector, build_pen_inspector,
    ArrowInspectorInputs, HighlighterInspectorInputs, LineInspectorInputs, PenInspectorInputs,
};
use text::{build_text_inspector, TextInspectorInputs};

const INSPECTOR_SIDEBAR_WIDTH: i32 = 242;

pub(super) struct InspectorParts {
    pub inspector_tabs: GtkBox,
    pub motion_tabs: GtkBox,
    pub motion_tab_btn: Button,
    pub text_tab_btn: Button,
    pub appearance_tab_btn: Button,
    pub watermark_tab_btn: Button,
    pub background_tab_btn: Button,
    pub colors_tab_btn: Button,
    pub inspector: GtkBox,
    pub inspector_stack: Stack,
}

/// Prebuilt content widgets assembled into tool-specific inspector panels.
///
/// Kept as one setup-facing input bag so `setup_editor_window_full` stays a
/// thin caller; child builders take narrower domain inputs internally.
pub(super) struct InspectorContentInputs<'a> {
    pub select_status_label: &'a Label,
    pub select_detail_label: &'a Label,
    pub select_geometry_label: &'a Label,
    pub select_hint_label: &'a Label,
    pub pen_inspector_list: &'a GtkBox,
    pub arrow_style_list: &'a GtkBox,
    pub arrow_thickness_list: &'a GtkBox,
    pub arrow_behavior_group: &'a GtkBox,
    pub line_inspector_list: &'a GtkBox,
    pub text_size_list: &'a GtkBox,
    pub font_family_list: &'a GtkBox,
    pub obfuscate_method_list: &'a GtkBox,
    pub number_options_list: &'a GtkBox,
    pub number_start_row: &'a GtkBox,
    pub number_size_list: &'a GtkBox,
    pub highlighter_inspector_list: &'a GtkBox,
    pub sidebar_utility_controls: &'a GtkBox,
    pub background_inspector: &'a GtkBox,
    pub colors_inspector: &'a GtkBox,
    pub placeholder_inspector: &'a GtkBox,
    pub motion_inspector: &'a GtkBox,
    pub motion_appearance_inspector: &'a GtkBox,
    pub motion_watermark_inspector: &'a GtkBox,
    pub motion_text_inspector: &'a GtkBox,
}

/// The left sidebar's empty shell: the night Transform panel (and the font
/// previews that replace it on the Text tab) mount their own rows and
/// scroll area into it. Width comes from the shell CSS's min-width, matching
/// the right inspector's 210px content column.
pub(super) fn build_empty_left_inspector() -> GtkBox {
    let shell = GtkBox::new(Orientation::Vertical, 0);
    shell.add_css_class("editor-left-inspector");
    shell.set_width_request(INSPECTOR_SIDEBAR_WIDTH);
    shell.set_hexpand(false);
    shell.set_vexpand(true);
    shell
}

pub(super) fn build_tool_inspectors(input: InspectorContentInputs<'_>) -> InspectorParts {
    let select_inspector = build_select_inspector(SelectInspectorInputs {
        select_status_label: input.select_status_label,
        select_detail_label: input.select_detail_label,
        select_geometry_label: input.select_geometry_label,
        select_hint_label: input.select_hint_label,
    });

    let pen_inspector = build_pen_inspector(PenInspectorInputs {
        pen_inspector_list: input.pen_inspector_list,
    });

    let arrow_inspector = build_arrow_inspector(ArrowInspectorInputs {
        arrow_style_list: input.arrow_style_list,
        arrow_thickness_list: input.arrow_thickness_list,
        arrow_behavior_group: input.arrow_behavior_group,
    });

    let line_inspector = build_line_inspector(LineInspectorInputs {
        line_inspector_list: input.line_inspector_list,
    });

    let text_inspector = build_text_inspector(TextInspectorInputs {
        text_size_list: input.text_size_list,
        font_family_list: input.font_family_list,
    });

    let obfuscate_inspector = build_obfuscate_inspector(ObfuscateInspectorInputs {
        obfuscate_method_list: input.obfuscate_method_list,
    });

    let number_inspector = build_number_inspector(NumberInspectorInputs {
        number_options_list: input.number_options_list,
        number_start_row: input.number_start_row,
        number_size_list: input.number_size_list,
    });

    let highlighter_inspector = build_highlighter_inspector(HighlighterInspectorInputs {
        highlighter_inspector_list: input.highlighter_inspector_list,
    });

    let inspector_tabs = GtkBox::new(Orientation::Horizontal, 8);
    inspector_tabs.add_css_class("editor-inspector-tabs");
    inspector_tabs.set_width_request(INSPECTOR_SIDEBAR_WIDTH);
    inspector_tabs.set_hexpand(false);
    inspector_tabs.set_halign(gtk4::Align::Fill);

    let background_tab_btn = Button::with_label(&t("Background"));
    background_tab_btn.set_has_frame(false);
    background_tab_btn.add_css_class("editor-inspector-tab-button");

    let colors_tab_btn = Button::with_label(&t("Colors"));
    colors_tab_btn.set_has_frame(false);
    colors_tab_btn.add_css_class("editor-inspector-tab-button");

    inspector_tabs.append(&background_tab_btn);
    inspector_tabs.append(&colors_tab_btn);

    // Motion tools are a second navigation row in the inspector column, under
    // the Static tabs and above their own scrolling page, so each tool's
    // controls sit directly beneath the tab that opened them.
    let motion_tabs = GtkBox::new(Orientation::Horizontal, 2);
    motion_tabs.add_css_class("editor-motion-navigation");
    motion_tabs.set_hexpand(false);
    motion_tabs.set_halign(gtk4::Align::Fill);
    motion_tabs.set_homogeneous(true);
    motion_tabs.set_visible(false);
    let motion_tab_btn = motion_nav_button(MotionNavIcon::Motion, "Motion", "Motion");
    motion_tab_btn.add_css_class("active-tool");
    let text_tab_btn = motion_nav_button(MotionNavIcon::Text, "Text", "Text");
    let appearance_tab_btn = motion_nav_button(MotionNavIcon::Canvas, "Canvas", "Appearance");
    let watermark_tab_btn = motion_nav_button(MotionNavIcon::Logo, "Logo", "Watermark");
    motion_tabs.append(&motion_tab_btn);
    motion_tabs.append(&text_tab_btn);
    motion_tabs.append(&appearance_tab_btn);
    motion_tabs.append(&watermark_tab_btn);

    let inspector = GtkBox::new(Orientation::Vertical, 0);
    inspector.add_css_class("editor-right-inspector");
    inspector.set_width_request(INSPECTOR_SIDEBAR_WIDTH);
    inspector.set_hexpand(false);
    inspector.set_vexpand(true);
    inspector.append(input.sidebar_utility_controls);
    inspector.append(&inspector_tabs);
    inspector.append(&motion_tabs);

    let inspector_stack = Stack::new();
    inspector_stack.set_hhomogeneous(false);
    inspector_stack.set_vhomogeneous(false);
    inspector_stack.set_width_request(INSPECTOR_SIDEBAR_WIDTH);
    inspector_stack.set_hexpand(false);
    inspector_stack.set_vexpand(false);
    input.background_inspector.set_visible(true);
    pen_inspector.set_visible(true);
    arrow_inspector.set_visible(true);
    line_inspector.set_visible(true);
    text_inspector.set_visible(true);
    highlighter_inspector.set_visible(true);
    obfuscate_inspector.set_visible(true);
    number_inspector.set_visible(true);
    input.colors_inspector.set_visible(true);
    input.placeholder_inspector.set_visible(true);
    select_inspector.set_visible(true);
    inspector_stack.add_named(input.background_inspector, Some("background"));
    inspector_stack.add_named(&select_inspector, Some("select"));
    inspector_stack.add_named(&pen_inspector, Some("pen"));
    inspector_stack.add_named(&arrow_inspector, Some("arrow"));
    inspector_stack.add_named(&line_inspector, Some("line"));
    inspector_stack.add_named(&text_inspector, Some("text"));
    inspector_stack.add_named(&highlighter_inspector, Some("highlighter"));
    inspector_stack.add_named(&obfuscate_inspector, Some("obfuscate"));
    inspector_stack.add_named(&number_inspector, Some("number"));
    inspector_stack.add_named(input.colors_inspector, Some("colors"));
    inspector_stack.add_named(input.placeholder_inspector, Some("placeholder"));
    input.motion_inspector.set_visible(true);
    inspector_stack.add_named(input.motion_inspector, Some("motion"));
    input.motion_appearance_inspector.set_visible(true);
    inspector_stack.add_named(input.motion_appearance_inspector, Some("motion-appearance"));
    input.motion_watermark_inspector.set_visible(true);
    inspector_stack.add_named(input.motion_watermark_inspector, Some("motion-watermark"));
    input.motion_text_inspector.set_visible(true);
    inspector_stack.add_named(input.motion_text_inspector, Some("motion-text"));
    inspector_stack.set_visible_child_name("placeholder");

    if std::env::var_os("APEXSHOT_DEBUG_WIDTHS").is_some() {
        let (min, _, _, _) = inspector.measure(Orientation::Horizontal, -1);
        eprintln!("[widths] inspector min={min}");
        let (min, _, _, _) = inspector_tabs.measure(Orientation::Horizontal, -1);
        eprintln!("[widths] inspector_tabs min={min}");
        let (min, _, _, _) = inspector_stack.measure(Orientation::Horizontal, -1);
        eprintln!("[widths] inspector_stack min={min}");
        for name in [
            "background",
            "colors",
            "placeholder",
            "motion",
            "motion-appearance",
            "motion-watermark",
            "motion-text",
            "select",
            "text",
        ] {
            if let Some(w) = inspector_stack.child_by_name(name) {
                let (m, _, _, _) = w.measure(Orientation::Horizontal, -1);
                eprintln!("[widths] page {name} min={m}");
            }
        }
        // The build-time measures above run before CSS applies; re-measure
        // once mapped, when the shell's real allocation is visible.
        let mapped_stack = inspector_stack.clone();
        inspector.connect_map(move |_| {
            let mapped_stack = mapped_stack.clone();
            gtk4::glib::idle_add_local_once(move || {
                let (m, _, _, _) = mapped_stack.measure(Orientation::Horizontal, -1);
                eprintln!("[widths] mapped inspector_stack min={m}");
                for name in [
                    "background",
                    "colors",
                    "placeholder",
                    "motion",
                    "motion-appearance",
                    "motion-watermark",
                    "motion-text",
                ] {
                    if let Some(w) = mapped_stack.child_by_name(name) {
                        let (m, _, _, _) = w.measure(Orientation::Horizontal, -1);
                        eprintln!("[widths] mapped page {name} min={m}");
                    }
                }
            });
        });
    }

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("editor-inspector-scroll");
    scroll.add_css_class("recording-editor-zoom-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_propagate_natural_height(false);
    scroll.set_propagate_natural_width(false);
    scroll.set_overlay_scrolling(true);
    scroll.set_child(Some(&inspector_stack));
    // Every tool page shares this scroller, so a page change has to start at
    // the top: otherwise opening Motion from a long palette lands half-way
    // down its controls. Only a real page swap resets it, not a redraw.
    inspector_stack.connect_visible_child_name_notify({
        let scroll = scroll.downgrade();
        move |stack| {
            let motion_page = matches!(
                stack.visible_child_name().as_deref(),
                Some("motion" | "motion-text" | "motion-appearance" | "motion-watermark")
            );
            if !motion_page {
                return;
            }
            if let Some(scroll) = scroll.upgrade() {
                scroll.vadjustment().set_value(0.0);
            }
        }
    });
    inspector.append(&scroll);

    InspectorParts {
        inspector_tabs,
        motion_tabs,
        motion_tab_btn,
        text_tab_btn,
        appearance_tab_btn,
        watermark_tab_btn,
        background_tab_btn,
        colors_tab_btn,
        inspector,
        inspector_stack,
    }
}

/// The four Motion tool pages, in navigation order.
#[derive(Clone, Copy)]
enum MotionNavIcon {
    Motion,
    Text,
    Canvas,
    Logo,
}

/// One Motion navigation item: a line icon above a short caption. The caption
/// ellipsizes and the button may shrink past its text, so a long translation
/// cannot widen the 242px inspector column.
fn motion_nav_button(kind: MotionNavIcon, caption: &str, full_name: &str) -> Button {
    let name = t(full_name);
    let button = Button::new();
    button.set_has_frame(false);
    button.set_can_target(true);
    button.add_css_class("editor-motion-nav-item");
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    let content = GtkBox::new(Orientation::Vertical, 3);
    content.set_halign(gtk4::Align::Center);
    content.set_valign(gtk4::Align::Center);
    content.append(&panel_line_icon(move |context| {
        draw_motion_nav_icon(context, kind)
    }));
    let label = Label::new(Some(&t(caption)));
    label.add_css_class("editor-motion-nav-caption");
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.5);
    label.set_max_width_chars(9);
    content.append(&label);
    button.set_child(Some(&content));
    button
}

fn draw_motion_nav_icon(context: &gtk4::cairo::Context, kind: MotionNavIcon) {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    match kind {
        MotionNavIcon::Motion => {
            // The two hollow nodes are a move's start and end; the curve
            // between them is the path it takes.
            context.new_sub_path();
            context.arc(4.0, 14.0, 2.0, 0.0, TAU);
            context.new_sub_path();
            context.arc(14.0, 4.0, 2.0, 0.0, TAU);
            context.move_to(5.4, 12.6);
            context.curve_to(11.0, 11.4, 7.0, 6.6, 12.6, 5.4);
        }
        MotionNavIcon::Text => {
            context.move_to(3.0, 4.0);
            context.line_to(15.0, 4.0);
            context.move_to(3.0, 4.0);
            context.line_to(3.0, 6.4);
            context.move_to(15.0, 4.0);
            context.line_to(15.0, 6.4);
            context.move_to(9.0, 4.0);
            context.line_to(9.0, 14.0);
            context.move_to(6.2, 14.0);
            context.line_to(11.8, 14.0);
        }
        MotionNavIcon::Canvas => {
            // The rear card shows only the outline the front one does not
            // cover, so the two shapes never cross.
            context.move_to(2.5, 10.5);
            context.line_to(2.5, 5.0);
            context.arc(5.0, 5.0, 2.5, PI, PI + FRAC_PI_2);
            context.line_to(11.5, 2.5);
            let (x, y, width, height, radius) = (5.5, 6.0, 10.0, 8.5, 2.0);
            context.new_sub_path();
            context.move_to(x + radius, y);
            context.line_to(x + width - radius, y);
            context.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
            context.line_to(x + width, y + height - radius);
            context.arc(
                x + width - radius,
                y + height - radius,
                radius,
                0.0,
                FRAC_PI_2,
            );
            context.line_to(x + radius, y + height);
            context.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
            context.line_to(x, y + radius);
            context.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
            context.close_path();
        }
        MotionNavIcon::Logo => {
            // A stamp: bulb handle, flared body, and the baseline it prints on.
            context.move_to(7.6, 5.6);
            context.line_to(7.6, 4.7);
            context.arc(9.0, 4.7, 1.4, PI, TAU);
            context.line_to(10.4, 5.6);
            context.move_to(6.5, 5.6);
            context.line_to(11.5, 5.6);
            context.line_to(12.8, 10.0);
            context.line_to(5.2, 10.0);
            context.close_path();
            context.move_to(3.5, 13.3);
            context.line_to(14.5, 13.3);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn inspector_children_own_tool_panel_builders() {
        let shell = include_str!("mod.rs");
        let select = include_str!("select.rs");
        let stroke = include_str!("stroke.rs");
        let number = include_str!("number.rs");
        assert!(
            shell.contains("mod select;")
                && shell.contains("mod stroke;")
                && shell.contains("mod number;")
                && select.contains("fn build_select_inspector")
                && stroke.contains("fn build_arrow_inspector")
                && stroke.contains("fn build_pen_inspector")
                && number.contains("fn build_number_inspector")
                && shell.contains("build_select_inspector(SelectInspectorInputs"),
            "inspector shell should dispatch to family-owned panel builders"
        );
    }

    #[test]
    fn inspector_body_scrolls_without_a_bottom_action_row() {
        let shell = include_str!("mod.rs");
        assert!(
            shell.contains("inspector.append(&scroll);")
                && shell.contains("scroll.set_child(Some(&inspector_stack));")
                && shell.contains("set_propagate_natural_height(false)")
                && !shell.contains("sidebar_actions"),
            "inspector content should scroll; Export lives in the top utility row"
        );
    }
}
