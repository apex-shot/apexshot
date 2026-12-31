//! What the app's own Rune windows share: controls, icons, sidebar rows and the
//! notice card. Colours come from the editors' theme.

mod chrome;
mod controls;
mod icons;

pub(crate) use chrome::{nav_row, notice_card};
// Only Settings draws these.
pub(crate) use controls::{button, field_fill, icon_button, ink, pressable, styled, RADIUS};
#[cfg(feature = "rune-settings")]
pub(crate) use controls::{hairline, HEIGHT};
#[cfg(feature = "rune-settings")]
pub(crate) use icons::app_icon;
pub(crate) use icons::{glyph, Glyph};
