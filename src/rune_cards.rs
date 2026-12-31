//! The small windows that come and go around a capture, drawn with Rune: the
//! Studio offer, AI names, the Cloud limit and sign-in, updates and the
//! display picker.
//!
//! Built with the `rune-cards` feature and selected with
//! `APEXSHOT_CARDS_BACKEND=rune`; the GTK windows stay the default. The cards
//! themselves are `rune_ui::card`, which the editors and Settings also draw.

pub(crate) mod ai_names;
pub(crate) mod cloud_limit;
pub(crate) mod display_picker;
#[cfg(test)]
mod gallery;
pub(crate) mod sign_in;
pub(crate) mod studio;
#[cfg(test)]
mod tests;
pub(crate) mod update;
pub(crate) mod window;

pub(crate) use window::selected;
