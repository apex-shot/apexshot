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

// The Windows crate includes this file by path, so each child is named too.
#[path = "rune_ui/card.rs"]
pub(crate) mod card;
#[path = "rune_ui/chrome.rs"]
mod chrome;
#[path = "rune_ui/cloud.rs"]
pub(crate) mod cloud;
#[path = "rune_ui/controls.rs"]
mod controls;
#[path = "rune_ui/icons.rs"]
mod icons;
#[path = "rune_ui/mark.rs"]
mod mark;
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
pub(crate) use mark::Icon;
