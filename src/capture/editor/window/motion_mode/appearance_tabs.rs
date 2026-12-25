//! Shared text tabs and line icons for inspector tools.
use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use gtk4::cairo::{Context, LineCap, LineJoin};
use gtk4::{prelude::*, Box as GtkBox, DrawingArea, Label, Orientation, ToggleButton};

use crate::i18n::t;

/// The text-only tab tray a tool page uses for its own sections. It uses the
/// same pill tray as the Appearance source tabs so every page's tabs match.
pub(super) fn panel_text_tabs() -> GtkBox {
    let tray = GtkBox::new(Orientation::Horizontal, 0);
    tray.add_css_class("recording-editor-bg-tabs");
    tray.add_css_class("editor-motion-source-tabs");
    tray.set_hexpand(true);
    tray.set_homogeneous(true);
    tray
}

/// One text-only tab. The caption is what it shows; the full name is its
/// tooltip and accessible name, so a short caption keeps its full meaning for
/// screen readers and for anyone on hover.
pub(super) fn panel_text_tab(caption: &str, full_name: &str) -> ToggleButton {
    let caption = t(caption);
    let full_name = t(full_name);
    let label = Label::new(Some(&caption));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let button = ToggleButton::new();
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_child(Some(&label));
    button.set_tooltip_text(Some(&full_name));
    button.update_property(&[gtk4::accessible::Property::Label(&full_name)]);
    button
}

/// An 18px line icon that inherits its control's foreground colour.
pub(in crate::capture::editor::window) fn panel_line_icon(
    draw: impl Fn(&Context) + 'static,
) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(ui_px(18.0));
    area.set_content_height(ui_px(18.0));
    area.set_halign(gtk4::Align::Center);
    area.set_valign(gtk4::Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, context, width, height| {
        let color = widget.color();
        context.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        context.set_line_cap(LineCap::Round);
        context.set_line_join(LineJoin::Round);
        let scale = (f64::from(width.min(height)) / 18.0).max(0.1);
        let _ = context.save();
        context.scale(scale, scale);
        context.set_line_width(ui_px_f(1.5));
        draw(context);
        let _ = context.stroke();
        let _ = context.restore();
    });
    area
}
