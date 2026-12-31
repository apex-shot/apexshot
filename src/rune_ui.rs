//! What the app's own Rune windows share: controls, icons, sidebar rows, the
//! notice card, and the upgrade and Cloud cards. Colours come from the editors'
//! theme.
// Each build of one window draws only its part of this.
#![cfg_attr(
    not(all(
        feature = "rune-settings",
        feature = "rune-history",
        feature = "rune-cards"
    )),
    allow(dead_code, unused_imports)
)]

pub(crate) mod card;
mod chrome;
pub(crate) mod cloud;
mod controls;
mod icons;
mod mark;

pub(crate) use chrome::{nav_row, notice_card};
// Only Settings draws these.
pub(crate) use controls::{button, field_fill, icon_button, ink, pressable, styled, RADIUS};
#[cfg(feature = "rune-settings")]
pub(crate) use controls::{hairline, HEIGHT};
#[cfg(feature = "rune-settings")]
pub(crate) use icons::app_icon;
pub(crate) use icons::{glyph, Glyph};
pub(crate) use mark::Icon;
