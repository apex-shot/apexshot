use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use gtk4::{prelude::*, Box as GtkBox, Button, Label, Orientation, Spinner};

use super::super::ui_support::footer_icon_button;
use crate::i18n::t;

pub(super) struct FooterParts {
    pub zoom_button: Button,
    pub zoom_label: Label,
    pub zoom_header_label: Label,
    pub zoom_popup: GtkBox,
    pub zoom_minus_btn: Button,
    pub zoom_plus_btn: Button,
    pub zoom_in_btn: Button,
    pub zoom_out_btn: Button,
    pub fit_to_screen_btn: Button,
    pub zoom_to_selection_btn: Button,
    pub copy_btn: Button,
    pub upload_btn: Button,
    pub save_btn: Button,
    pub save_spinner: Spinner,
}

/// The normal Share and Export faces are restored after progress and feedback.
pub(super) fn set_action_face(button: &Button, label: &str) {
    let share = button.has_css_class("editor-transform-cloud-icon");
    let upgrade = button.has_css_class("editor-export-upgrade");
    let icon = gtk4::DrawingArea::new();
    icon.set_content_width(ui_px(16.0));
    icon.set_content_height(ui_px(16.0));
    icon.set_valign(gtk4::Align::Center);
    icon.set_draw_func(move |area, cr, width, height| {
        cr.scale(f64::from(width) / 16.0, f64::from(height) / 16.0);
        let color = area.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        cr.set_line_width(ui_px_f(1.35));
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        cr.set_line_join(gtk4::cairo::LineJoin::Round);
        if upgrade {
            // Cut the arrow out of the disc so the gradient shows through.
            cr.push_group();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.arc(8.0, 8.0, 7.5, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_operator(gtk4::cairo::Operator::Clear);
            cr.move_to(8.0, 11.5);
            cr.line_to(8.0, 4.5);
            cr.move_to(4.9, 7.6);
            cr.line_to(8.0, 4.5);
            cr.line_to(11.1, 7.6);
            let _ = cr.stroke();
            let _ = cr.pop_group_to_source();
            let _ = cr.paint();
            return;
        }
        if share {
            for (x, y) in [(3.0, 8.0), (12.5, 3.0), (12.5, 13.0)] {
                cr.new_sub_path();
                cr.arc(x, y, 2.0, 0.0, std::f64::consts::TAU);
            }
            cr.move_to(4.8, 7.1);
            cr.line_to(10.7, 3.9);
            cr.move_to(4.8, 8.9);
            cr.line_to(10.7, 12.1);
        } else {
            cr.move_to(5.0, 4.0);
            cr.line_to(8.0, 1.0);
            cr.line_to(11.0, 4.0);
            cr.move_to(8.0, 1.0);
            cr.line_to(8.0, 10.0);
            cr.move_to(4.5, 6.0);
            cr.line_to(3.5, 6.0);
            cr.curve_to(2.0, 6.0, 2.0, 7.0, 2.0, 8.0);
            cr.line_to(2.0, 13.0);
            cr.curve_to(2.0, 14.0, 2.5, 15.0, 4.0, 15.0);
            cr.line_to(12.0, 15.0);
            cr.curve_to(13.5, 15.0, 14.0, 14.0, 14.0, 13.0);
            cr.line_to(14.0, 8.0);
            cr.curve_to(14.0, 7.0, 14.0, 6.0, 12.5, 6.0);
            cr.line_to(11.5, 6.0);
        }
        let _ = cr.stroke();
    });
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.set_halign(gtk4::Align::Center);
    row.append(&icon);
    row.append(&Label::new(Some(label)));
    button.set_child(Some(&row));
}

/// Only a Studio export that exhausted its trial should offer an upgrade.
/// The click handler still runs the normal export gate, including its retry.
pub(super) fn sync_export_face(button: &Button, access: &crate::studio_entitlement::StudioAccess) {
    use crate::studio_entitlement::{StudioAccess, StudioEntitlementError};
    // Busy and success faces own their child until export completes.
    if !button.is_sensitive() || button.has_css_class("editor-button-success") {
        return;
    }
    let upgrade = matches!(
        access,
        StudioAccess::Blocked(StudioEntitlementError::NotActivated)
    );
    if button.has_css_class("editor-export-upgrade") == upgrade {
        return;
    }
    if upgrade {
        button.add_css_class("editor-export-upgrade");
        set_action_face(button, &t("Upgrade"));
    } else {
        button.remove_css_class("editor-export-upgrade");
        set_action_face(button, &t("Export"));
    }
}

fn build_zoom_row(label: &str, shortcut: &str) -> (Button, GtkBox) {
    let row = GtkBox::new(Orientation::Horizontal, 0);
    row.add_css_class("editor-footer-zoom-row");

    let label_widget = Label::new(Some(label));
    label_widget.set_hexpand(true);
    label_widget.set_xalign(0.0);

    let shortcut_box = GtkBox::new(Orientation::Horizontal, 4);
    shortcut_box.add_css_class("editor-footer-zoom-shortcut-box");

    for part in shortcut.split(' ') {
        let part_label = Label::new(Some(part));
        part_label.add_css_class("editor-footer-zoom-shortcut-part");
        shortcut_box.append(&part_label);
    }

    row.append(&label_widget);
    row.append(&shortcut_box);

    let btn = Button::builder()
        .has_frame(false)
        .css_classes(["flat", "editor-footer-zoom-action-btn"])
        .child(&row)
        .build();

    (btn, row)
}

pub(super) fn build_footer(copy_icon_name: &str, upload_icon_name: &str) -> FooterParts {
    let zoom_button = Button::new();
    zoom_button.set_has_frame(false);
    zoom_button.set_tooltip_text(Some(&t("Zoom controls")));
    zoom_button.add_css_class("editor-footer-zoom-button");

    let zoom_label = Label::new(Some("100%"));
    zoom_label.add_css_class("editor-footer-zoom-label");
    zoom_button.set_child(Some(&zoom_label));

    let zoom_minus_btn = Button::with_label("-");
    zoom_minus_btn.add_css_class("editor-floating-zoom-step");
    zoom_minus_btn.add_css_class("flat");

    let zoom_plus_btn = Button::with_label("+");
    zoom_plus_btn.add_css_class("editor-floating-zoom-step");
    zoom_plus_btn.add_css_class("flat");

    let zoom_popup = GtkBox::new(Orientation::Vertical, 0);
    zoom_popup.add_css_class("editor-footer-zoom-popup");
    zoom_popup.set_halign(gtk4::Align::Start);
    zoom_popup.set_valign(gtk4::Align::End);
    zoom_popup.set_margin_start(ui_px(16.0));
    zoom_popup.set_margin_bottom(ui_px(16.0));
    zoom_popup.set_visible(false);

    // Header
    let zoom_header = GtkBox::new(Orientation::Horizontal, 0);
    zoom_header.add_css_class("editor-footer-zoom-header");

    let zoom_header_label = Label::new(Some("100%"));
    zoom_header_label.set_hexpand(true);
    zoom_header_label.set_xalign(0.5);
    zoom_header_label.add_css_class("editor-footer-zoom-header-label");

    zoom_header.append(&zoom_header_label);

    // List of actions
    let zoom_list = GtkBox::new(Orientation::Vertical, 0);
    zoom_list.add_css_class("editor-footer-zoom-list");

    let (zoom_in_btn, _) = build_zoom_row(&t("Zoom In"), "Ctrl +");
    let (zoom_out_btn, _) = build_zoom_row(&t("Zoom Out"), "Ctrl -");
    let (fit_to_screen_btn, _) = build_zoom_row("Fit to Screen", "Ctrl 0");
    let (zoom_to_selection_btn, _) = build_zoom_row(&t("Zoom to Selection"), "Ctrl 2");

    let sep1 = GtkBox::new(Orientation::Horizontal, 0);
    sep1.add_css_class("editor-footer-zoom-separator");

    zoom_list.append(&zoom_in_btn);
    zoom_list.append(&zoom_out_btn);
    zoom_list.append(&fit_to_screen_btn);
    zoom_list.append(&zoom_to_selection_btn);

    zoom_popup.append(&zoom_header);
    zoom_popup.append(&sep1);
    zoom_popup.append(&zoom_list);

    let (copy_btn, _) = footer_icon_button(copy_icon_name, &t("Copy to clipboard"));
    let (upload_btn, _) = footer_icon_button(upload_icon_name, &t("Upload to cloud"));

    let save_btn = Button::new();
    set_action_face(&save_btn, &t("Export"));
    save_btn.set_has_frame(false);
    save_btn.add_css_class("editor-done-button");
    save_btn.add_css_class("body");
    save_btn.set_valign(gtk4::Align::Center);

    let save_spinner = Spinner::new();
    save_spinner.set_size_request(ui_px(12.0), ui_px(12.0));
    save_spinner.set_visible(false);
    save_spinner.set_valign(gtk4::Align::Center);

    FooterParts {
        zoom_button,
        zoom_label,
        zoom_header_label,
        zoom_popup,
        zoom_minus_btn,
        zoom_plus_btn,
        zoom_in_btn,
        zoom_out_btn,
        fit_to_screen_btn,
        zoom_to_selection_btn,
        copy_btn,
        upload_btn,
        save_btn,
        save_spinner,
    }
}
