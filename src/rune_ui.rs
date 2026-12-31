//! What the app's own Rune windows share: controls, icons, sidebar rows and the
//! notice card. Colours come from the editors' theme.

#[path = "rune_ui/chrome.rs"]
mod chrome;
#[path = "rune_ui/controls.rs"]
mod controls;
#[path = "rune_ui/icons.rs"]
mod icons;
#[cfg(any(feature = "rune-settings", feature = "rune-history"))]
#[path = "rune_ui/update.rs"]
mod update;

pub(crate) use chrome::{nav_row, notice_card};
#[cfg(any(feature = "rune-settings", feature = "rune-history"))]
pub(crate) use update::{update_card, Update};
// Only Settings draws these.
pub(crate) use controls::{button, field_fill, icon_button, ink, pressable, styled, RADIUS};
#[cfg(feature = "rune-settings")]
pub(crate) use controls::{hairline, HEIGHT};
#[cfg(feature = "rune-settings")]
pub(crate) use icons::app_icon;
pub(crate) use icons::{glyph, Glyph};
