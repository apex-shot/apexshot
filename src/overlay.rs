//! GTK4 overlay for interactive area selection
//!
//! This module provides a full-screen transparent window that allows users
//! to select a screen area using mouse drag. Only used for X11 backend.

mod api;
mod background;
mod capture_menu;
mod capture_menu_icons;
pub(crate) mod drawing;
mod geometry;
mod hit_testing;
pub(crate) mod icons;
pub(crate) mod layout;
pub(crate) mod monitor_picker;
mod state;
mod window;

#[cfg(test)]
mod tests;

pub(crate) use api::select_area_from_capture_with_gtk_from_capture_menu;
pub use api::{
    select_area, select_area_from_capture, select_area_from_capture_with_gtk,
    select_area_from_capture_with_gtk_on_monitor, select_area_from_image,
    select_crosshair_from_capture_with_gtk, select_crosshair_from_capture_with_gtk_on_monitor,
    select_window_from_capture_with_gtk, AreaSelector, OverlaySelection, SelectionArea,
    SelectionError, SelectionResult,
};
pub(crate) use capture_menu::choose_capture_mode_on_layer_shell;
pub use capture_menu::{choose_capture_mode, CaptureMenuAction, CaptureMenuResult};
pub(crate) use monitor_picker::default_target_monitor_choice;
#[cfg(all(feature = "rune-cards", not(target_os = "windows")))]
pub use monitor_picker::run_display_picker;
pub use monitor_picker::{list_monitors, select_target_monitor_choice, MonitorChoice};
