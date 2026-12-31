//! The small windows that come and go around a capture: offers, sign-in,
//! updates and the display picker.
//!
//! What each says is in `content`, and `styles` holds three ways of drawing
//! it, to choose between. The pictures are drawn by
//! `scripts/render-card-icons.py`. Nothing here is wired to the windows yet.

mod content;
#[cfg(test)]
mod gallery;
mod icon;
mod shell;
mod styles;
