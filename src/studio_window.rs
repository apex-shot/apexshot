//! The Studio offer as a window of its own.
//!
//! The release highlights end on the Studio tools they name, so the moment a
//! reader acknowledges them is when the price belongs on screen. The window
//! hosts the same purchase card the editors raise, stating what Studio adds,
//! what it costs, and the two honest ways out. Only someone without Studio
//! reaches it, and the shared promo slot keeps it from stacking behind another
//! promotion. Both builds compile this file through `#[path]`.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib, Application, ApplicationWindow, EventControllerKey, PropagationPhase};

use crate::studio_upsell::{px, standalone_purchase_card};

/// The card's width at 100% scale, matching the purchase card's own.
const CARD_WIDTH: f64 = 600.0;

/// Present the Studio offer and block until its window closes.
pub fn show() -> anyhow::Result<()> {
    let Some(_slot) = crate::promo_slot::try_claim(crate::promo_slot::KIND_STUDIO_OFFER) else {
        eprintln!(
            "[studio-window] Another promotion window is open; leaving the Studio offer for later."
        );
        return Ok(());
    };
    crate::usage_telemetry::record_studio_upsell_shown();

    #[cfg(all(feature = "rune-cards", not(target_os = "windows")))]
    if crate::rune_cards::selected() {
        let (title, body) = crate::studio_upsell::offer_copy();
        crate::rune_cards::studio::run(title, body);
        return Ok(());
    }

    let app = Application::builder()
        .application_id(crate::app_identity::app_id())
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        prepare_ui();
        if let Some(existing) = app.windows().first() {
            existing.present();
            return;
        }
        build_window(app);
    });

    let _ = app.run_with_args::<String>(&[]);
    Ok(())
}

fn build_window(app: &Application) {
    let dark = prefers_dark();
    let window = ApplicationWindow::builder()
        .application(app)
        .title(crate::i18n::t("Unlock ApexShot Studio"))
        .default_width(px(CARD_WIDTH))
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("apexshot-studio-prompt");

    let dismiss: Rc<dyn Fn()> = Rc::new({
        let window = window.downgrade();
        move || {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });

    let handle = gtk4::WindowHandle::new();
    handle.set_child(Some(&standalone_purchase_card(dark, dismiss.clone())));
    window.set_child(Some(&handle));

    let keys = EventControllerKey::new();
    keys.set_propagation_phase(PropagationPhase::Capture);
    keys.connect_key_pressed({
        let dismiss = dismiss.clone();
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dismiss();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);

    window.present();
}

/// The per-build theme, text, and icon preparation the other cards use.
///
/// The purchase card draws the bundled check marks, and those names only
/// resolve once this process has registered the icon resource; without this
/// call they fall back to the missing-image box.
#[cfg(not(target_os = "windows"))]
fn prepare_ui() {
    crate::capture::editor::ui_support::apply_theme_to_gtk();
    relm4_icons::initialize_icons(
        crate::capture::editor::window::icon_names::GRESOURCE_BYTES,
        crate::capture::editor::window::icon_names::RESOURCE_PREFIX,
    );
}

#[cfg(target_os = "windows")]
fn prepare_ui() {
    crate::platform::sharpen_text();
    crate::icons::install();
}

#[cfg(not(target_os = "windows"))]
fn prefers_dark() -> bool {
    crate::capture::editor::ui_support::prefers_dark_glass_theme()
}

#[cfg(target_os = "windows")]
fn prefers_dark() -> bool {
    crate::settings::windowing::prefers_dark_glass_theme()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card's check marks are bundled icon names, so the window has to
    /// register their resource before it builds anything; without it they
    /// render as the missing-image box.
    #[test]
    fn the_card_icons_resolve_once_the_window_prepares() {
        let Some(found) = crate::test_support::with_gtk(|| {
            prepare_ui();
            let display = gtk4::gdk::Display::default()?;
            let theme = gtk4::IconTheme::for_display(&display);
            Some(theme.has_icon(crate::capture::editor::window::icon_names::custom::CHECK_SYMBOLIC))
        }) else {
            return;
        };
        assert_eq!(
            found,
            Some(true),
            "the purchase card's check marks must resolve to a real icon"
        );
    }
}
