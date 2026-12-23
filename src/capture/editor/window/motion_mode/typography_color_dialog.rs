//! Windows color picker for the Motion text color control.
//!
//! The Linux editor samples the desktop portal's color picker; Windows has no
//! portal, so this opens GTK's native color dialog instead.

use std::rc::Rc;

/// Build a button action that asks for a colour and applies the picked RGB.
pub(super) fn pick_color_dialog(
    set_color: Rc<dyn Fn((u8, u8, u8))>,
    notify: Rc<dyn Fn()>,
) -> Rc<dyn Fn()> {
    Rc::new(move || {
        let set_color = set_color.clone();
        let notify = notify.clone();
        let dialog = gtk4::ColorDialog::builder().modal(true).build();
        dialog.choose_rgba(
            None::<&gtk4::Window>,
            None::<&gtk4::gdk::RGBA>,
            None::<&gtk4::gio::Cancellable>,
            move |result| {
                if let Ok(rgba) = result {
                    let rgb = (
                        (rgba.red() * 255.0).round().clamp(0.0, 255.0) as u8,
                        (rgba.green() * 255.0).round().clamp(0.0, 255.0) as u8,
                        (rgba.blue() * 255.0).round().clamp(0.0, 255.0) as u8,
                    );
                    set_color(rgb);
                    notify();
                }
            },
        );
    })
}
