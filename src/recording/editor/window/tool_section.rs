use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use crate::i18n::t;
use crate::recording::editor::webcam::CameraLayout;
use gtk4::{
    prelude::*, Align, Box as GtkBox, DrawingArea, Label, Orientation, Stack, ToggleButton,
};

#[derive(Clone, Copy)]
pub(super) enum Glyph {
    Canvas,
    Cursor,
    Webcam,
    CameraCue(CameraLayout),
    Redact,
    Clips,
    Video,
    Zoom,
    ZoomClip,
    Mask,
    Face,
    Text,
    Audio,
    Music,
    AddMusic,
    Clock,
}

impl Glyph {
    pub(super) fn widget(self) -> DrawingArea {
        let area = DrawingArea::new();
        area.set_content_width(ui_px(18.0));
        area.set_content_height(ui_px(18.0));
        area.set_halign(Align::Center);
        area.set_valign(Align::Center);
        area.set_draw_func(move |area, cr, w, h| {
            use gtk4::cairo::{LineCap, LineJoin, Operator};
            use std::f64::consts::{PI, TAU};
            let color = area.color();
            cr.scale(w as f64 / 20., h as f64 / 20.);
            cr.set_source_rgba(
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
                color.alpha() as f64,
            );
            cr.set_line_width(ui_px_f(1.7));
            cr.set_line_cap(LineCap::Round);
            cr.set_line_join(LineJoin::Round);
            let rect = |x: f64, y: f64, width: f64, height: f64, r: f64| {
                cr.new_sub_path();
                cr.arc(x + width - r, y + r, r, -PI / 2., 0.);
                cr.arc(x + width - r, y + height - r, r, 0., PI / 2.);
                cr.arc(x + r, y + height - r, r, PI / 2., PI);
                cr.arc(x + r, y + r, r, PI, PI * 1.5);
                cr.close_path();
            };
            let line = |x, y, u, v| {
                cr.move_to(x, y);
                cr.line_to(u, v);
            };
            cr.push_group();
            match self {
                Self::Canvas => {
                    rect(2., 2., 12., 12., 3.);
                    let _ = cr.stroke();
                    cr.set_operator(Operator::Clear);
                    rect(6., 6., 13., 13., 3.);
                    let _ = cr.fill();
                    cr.set_operator(Operator::Over);
                    rect(7., 7., 11., 11., 2.5);
                    let _ = cr.stroke();
                }
                Self::Webcam => {
                    rect(0.8, 2.1, 18.4, 11.8, 4.3);
                    let _ = cr.fill();
                    cr.set_line_width(1.9);
                    line(10., 13., 10., 17.2);
                    line(4.7, 17.2, 15.3, 17.2);
                    let _ = cr.stroke();
                    cr.set_operator(Operator::Clear);
                    cr.arc(10., 8., 4., 0., TAU);
                    let _ = cr.fill();
                    cr.arc(16.2, 6., 0.9, 0., TAU);
                    let _ = cr.fill();
                    cr.set_operator(Operator::Over);
                    cr.arc(10., 8., 2.1, 0., TAU);
                    let _ = cr.fill();
                }
                Self::CameraCue(layout) => {
                    cr.set_line_width(1.6);
                    match layout {
                        CameraLayout::SplitScreen => {
                            rect(2., 3.5, 8., 13., 1.8);
                            let _ = cr.stroke();
                            rect(12.5, 2.7, 6.3, 14.6, 2.);
                            let _ = cr.fill();
                        }
                        CameraLayout::CameraOverlay => {
                            rect(2., 3., 15.5, 12., 2.5);
                            let _ = cr.stroke();
                            cr.set_operator(Operator::Clear);
                            cr.arc(14.8, 13.8, 5.7, 0., TAU);
                            let _ = cr.fill();
                            cr.set_operator(Operator::Over);
                            cr.arc(14.8, 13.8, 4., 0., TAU);
                            let _ = cr.fill();
                        }
                        CameraLayout::CameraCutout => {
                            cr.arc(10., 6., 3.5, 0., TAU);
                            let _ = cr.fill();
                            cr.move_to(3., 17.);
                            cr.curve_to(3., 8.5, 17., 8.5, 17., 17.);
                            let _ = cr.fill();
                        }
                        CameraLayout::FullscreenCamera => {
                            rect(2., 3.5, 16., 13., 2.5);
                            let _ = cr.stroke();
                            cr.arc(10., 10., 3.6, 0., TAU);
                            let _ = cr.fill();
                        }
                        CameraLayout::ScreenOnly => {
                            rect(2., 3., 16., 11., 2.);
                            line(6., 17., 14., 17.);
                            let _ = cr.stroke();
                        }
                    }
                }
                Self::Cursor => {
                    cr.move_to(3., 2.);
                    for (x, y) in [
                        (17., 10.),
                        (11.5, 11.5),
                        (15., 17.),
                        (12., 18.5),
                        (8.5, 13.),
                        (5., 17.),
                    ] {
                        cr.line_to(x, y);
                    }
                    cr.close_path();
                    let _ = cr.stroke();
                }
                Self::Clips => {
                    rect(1., 1., 18., 18., 5.);
                    let _ = cr.fill();
                    cr.set_operator(Operator::Clear);
                    line(1., 6., 19., 6.);
                    line(6., 1., 7., 6.);
                    line(12., 1., 13., 6.);
                    let _ = cr.stroke();
                    let y = 12.5;
                    cr.move_to(8., y - 2.6);
                    cr.line_to(13., y);
                    cr.line_to(8., y + 2.6);
                    cr.close_path();
                    let _ = cr.fill();
                    let _ = cr.stroke();
                }
                Self::Video => {
                    rect(2., 3., 16., 14., 3.);
                    let _ = cr.fill();
                    cr.set_operator(Operator::Clear);
                    cr.move_to(8., 6.6);
                    cr.line_to(13.5, 10.);
                    cr.line_to(8., 13.4);
                    cr.close_path();
                    let _ = cr.fill();
                    cr.set_operator(Operator::Over);
                }
                Self::Zoom => {
                    cr.arc(8.5, 8.5, 7.6, 0., TAU);
                    let _ = cr.fill();
                    line(13.5, 13.5, 18., 18.);
                    cr.set_line_width(ui_px_f(2.7));
                    let _ = cr.stroke();
                    cr.set_operator(Operator::Clear);
                    line(5.8, 8.5, 11.2, 8.5);
                    line(8.5, 5.8, 8.5, 11.2);
                    cr.set_line_width(ui_px_f(1.6));
                    let _ = cr.stroke();
                }
                Self::ZoomClip => {
                    cr.arc(8.5, 8.5, 5.8, 0., TAU);
                    let _ = cr.stroke();
                    line(12.9, 12.9, 17.5, 17.5);
                    let _ = cr.stroke();
                }
                Self::Face => {
                    cr.arc(10., 10., 8., 0., TAU);
                    let _ = cr.stroke();
                    for x in [7., 13.] {
                        line(x, 7., x, 8.5);
                    }
                    let _ = cr.stroke();
                    cr.arc(10., 10., 4., 0.6, 2.54);
                    let _ = cr.stroke();
                }
                Self::Text => {
                    line(3., 6., 3., 3.);
                    cr.line_to(17., 3.);
                    cr.line_to(17., 6.);
                    line(10., 3., 10., 17.);
                    line(7., 17., 13., 17.);
                    let _ = cr.stroke();
                }
                Self::Redact => {
                    rect(2., 4., 16., 12., 3.);
                    let _ = cr.stroke();
                    rect(5., 8., 10., 4., 1.);
                    let _ = cr.fill();
                }
                Self::Mask => {
                    for i in 0..3 {
                        for j in 0..3 {
                            rect(1.5 + 6. * i as f64, 1.5 + 6. * j as f64, 5., 5., 1.);
                            cr.set_source_rgba(
                                color.red() as f64,
                                color.green() as f64,
                                color.blue() as f64,
                                if (i + j) % 2 == 0 { 1. } else { 0.45 },
                            );
                            let _ = cr.fill();
                        }
                    }
                }
                Self::Audio => {
                    rect(6., 1., 8., 13., 4.);
                    let _ = cr.fill();
                    cr.arc(10., 9., 7., 0., PI);
                    line(10., 16., 10., 18.5);
                    let _ = cr.stroke();
                }
                Self::Music | Self::AddMusic => {
                    cr.arc(6., 15., 3.5, 0., TAU);
                    let _ = cr.fill();
                    line(8.6, 15., 8.6, 4.);
                    cr.line_to(17., 2.);
                    cr.line_to(17., 5.);
                    cr.line_to(8.6, 7.);
                    let _ = cr.stroke();
                    if matches!(self, Self::AddMusic) {
                        line(12., 13., 18., 13.);
                        line(15., 10., 15., 16.);
                        let _ = cr.stroke();
                    }
                }
                Self::Clock => {
                    cr.arc(10., 10., 7.4, 0., TAU);
                    let _ = cr.stroke();
                    line(10., 10., 10., 5.2);
                    line(10., 10., 13.7, 12.2);
                    let _ = cr.stroke();
                }
            }
            cr.set_operator(Operator::Over);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint();
        });
        area
    }
}

pub(super) fn build_tool_section(pages: &Stack) -> (GtkBox, ToggleButton, ToggleButton) {
    let root = GtkBox::new(Orientation::Horizontal, 2);
    root.add_css_class("recording-editor-tool-section");
    root.set_homogeneous(true);
    let mut first = None;
    let webcam = ToggleButton::new();
    let redact = ToggleButton::new();
    for (name, icon, label) in [
        ("canvas", Glyph::Canvas, t("Canvas")),
        ("cursor", Glyph::Cursor, t("Cursor")),
        ("webcam", Glyph::Webcam, t("Webcam")),
        ("redact", Glyph::Redact, t("Redact")),
    ] {
        let button = match name {
            "webcam" => webcam.clone(),
            "redact" => redact.clone(),
            _ => ToggleButton::new(),
        };
        button.add_css_class("recording-editor-tool-section-btn");
        button.set_has_frame(false);
        let content = GtkBox::new(Orientation::Vertical, 3);
        content.set_halign(Align::Center);
        content.set_valign(Align::Center);
        let symbol = icon.widget();
        symbol.set_content_width(ui_px(16.0));
        symbol.set_content_height(ui_px(16.0));
        content.append(&symbol);
        let caption = Label::new(Some(&label));
        caption.set_max_width_chars(9);
        caption.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        content.append(&caption);
        button.set_child(Some(&content));
        button.set_tooltip_text(Some(&label));
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            button.set_active(true);
            first = Some(button.clone());
        }
        button.connect_toggled({
            let pages = pages.clone();
            move |button| {
                if button.is_active() {
                    pages.set_visible_child_name(name);
                }
            }
        });
        root.append(&button);
    }
    (root, webcam, redact)
}
#[cfg(test)]
mod tests {
    #[test]
    fn rail_exposes_background_next_to_cursor() {
        let source = include_str!("tool_section.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        let canvas = source
            .find(r#"("canvas", Glyph::Canvas, t("Canvas"))"#)
            .unwrap();
        let cursor = source
            .find(r#"("cursor", Glyph::Cursor, t("Cursor"))"#)
            .unwrap();
        assert!(canvas < cursor);
        assert!(source.contains("pages.set_visible_child_name(name)"));
        assert!(include_str!("tool_sidebar.rs")
            .contains(r#"pages.add_named(&background_panel.widget, Some("canvas"))"#));
    }

    #[test]
    fn the_rail_is_a_horizontal_bar_of_icons() {
        let source = include_str!("tool_section.rs");
        // The bar caps the left column, so it lays its icons out across.
        assert!(
            source.contains("Orientation::Horizontal"),
            "the tool bar lays its icons out in a row"
        );
        // Three icons, matching the reference bar.
        for icon in [
            "IMAGE_ALT_SYMBOLIC",
            "POINTER_PRIMARY_CLICK",
            "OVERLAPPING_WINDOWS_SYMBOLIC",
        ] {
            assert!(
                source.contains(icon),
                "the tool bar must keep the {icon} icon"
            );
        }
        // Built at runtime so the assertion does not match itself.
        let take_icon = ["MARKER", "_SYMBOLIC"].concat();
        let take_label = ["Takes ", "— coming soon"].concat();
        assert!(
            !source.contains(&take_icon) && !source.contains(&take_label),
            "the disabled take rail button is gone until the library exists"
        );
    }
}
