use super::{fill_slider_rounded_rect, ui_px_i, widget_is_light};
use crate::recording::editor::webcam::CameraLayout;
use gtk4::{gdk_pixbuf::Pixbuf, prelude::*, DrawingArea};

pub(super) fn thumbnail(layout: CameraLayout) -> DrawingArea {
    use CameraLayout::*;
    macro_rules! samples {
        ($name:literal) => {{
            let light =
                include_bytes!(concat!("../../../../assets/webcam-layouts/", $name, ".jpg"));
            let dark = include_bytes!(concat!(
                "../../../../assets/webcam-layouts/",
                $name,
                "-dark.jpg"
            ));
            (light.as_slice(), dark.as_slice())
        }};
    }
    let (light, dark) = match layout {
        CameraOverlay => samples!("bubble"),
        SplitScreen => samples!("split"),
        CameraCutout => samples!("cutout"),
        FullscreenCamera => samples!("camera"),
        ScreenOnly => samples!("screen"),
    };
    let light = Pixbuf::from_read(light).expect("embedded light webcam sample");
    let dark = Pixbuf::from_read(dark).expect("embedded dark webcam sample");
    let area = DrawingArea::new();
    area.set_content_height(ui_px_i(68));
    area.set_hexpand(true);
    area.add_css_class("recording-editor-webcam-thumbnail");
    area.set_draw_func(move |area, cr, width, height| {
        let image = if widget_is_light(area) { &light } else { &dark };
        let (w, h) = (f64::from(width), f64::from(height));
        fill_slider_rounded_rect(cr, 0.0, 0.0, w, h, f64::from(ui_px_i(9)));
        cr.clip();
        let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
        let scale = (w / iw).max(h / ih);
        cr.translate((w - iw * scale) / 2.0, (h - ih * scale) / 2.0);
        cr.scale(scale, scale);
        cr.set_source_pixbuf(image, 0.0, 0.0);
        let _ = cr.paint();
    });
    area
}
