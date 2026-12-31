//! The small windows that come and go around a capture: offers, sign-in,
//! updates and the display picker.
//!
//! Each is one card: an icon, a line or two and one action. The icons are
//! drawn by `scripts/render-card-icons.py`. The views are not yet wired to
//! what the windows do.

mod cards;
#[cfg(test)]
mod gallery;
mod icon;
mod shell;
