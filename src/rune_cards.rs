//! The small windows that come and go around a capture, drawn with Rune: the
//! Studio offer, AI names, the Cloud limit and sign-in, updates and the
//! display picker.
//!
//! Built with the `rune-cards` feature and selected with
//! `APEXSHOT_CARDS_BACKEND=rune`; the GTK windows stay the default. The white
//! marks are drawn by `scripts/render-card-icons.py`.

pub(crate) mod ai_names;
pub(crate) mod card;
pub(crate) mod cloud_limit;
pub(crate) mod display_picker;
#[cfg(test)]
mod gallery;
pub(crate) mod icon;
pub(crate) mod sign_in;
pub(crate) mod studio;
#[cfg(test)]
mod tests;
pub(crate) mod update;
pub(crate) mod window;

pub(crate) use window::selected;
