//! The small windows that come and go around a capture, drawn with Rune: the
//! Studio offer, AI names, the Cloud limit and sign-in, updates and the
//! display picker.
//!
//! Built with the `rune-cards` feature and selected with
//! `APEXSHOT_CARDS_BACKEND=rune`; the GTK windows stay the default. The white
//! marks are drawn by `scripts/render-card-icons.py`.

// The Windows crate includes this file by path, so each child is named too.
#[path = "rune_cards/ai_names.rs"]
pub(crate) mod ai_names;
#[path = "rune_cards/card.rs"]
pub(crate) mod card;
#[path = "rune_cards/cloud_limit.rs"]
pub(crate) mod cloud_limit;
// Only wlroots and X11 ask which display to capture.
#[cfg(not(target_os = "windows"))]
#[path = "rune_cards/display_picker.rs"]
pub(crate) mod display_picker;
#[cfg(all(test, not(target_os = "windows")))]
#[path = "rune_cards/gallery.rs"]
mod gallery;
#[path = "rune_cards/icon.rs"]
pub(crate) mod icon;
#[path = "rune_cards/sign_in.rs"]
pub(crate) mod sign_in;
#[path = "rune_cards/studio.rs"]
pub(crate) mod studio;
#[cfg(test)]
#[path = "rune_cards/tests.rs"]
mod tests;
// The Windows update window installs in its own way and stays GTK.
#[cfg(not(target_os = "windows"))]
#[path = "rune_cards/update.rs"]
pub(crate) mod update;
#[path = "rune_cards/window.rs"]
pub(crate) mod window;

pub(crate) use window::selected;
