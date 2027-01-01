#![allow(deprecated)]

//! Rust UI shell for the Windows build.
//!
//! This crate owns the GTK4 surfaces that the Windows package runs as a
//! separate process. The settings pages are shared verbatim with the Linux
//! binary (`#[path]` includes), while the platform modules below provide the
//! handful of Linux APIs those pages expect.

pub mod ai_names;
pub mod app_identity;

#[path = "../../src/app_links.rs"]
pub mod app_links;

/// Re-editable annotation sidecars: the files and format the Linux editor
/// writes, so an exported image reopens with its annotations as objects on
/// either platform.
#[allow(clippy::too_many_arguments, clippy::wrong_self_convention, dead_code)]
pub mod annotations {
    #[path = "../../../src/annotations/schema.rs"]
    #[rustfmt::skip]
    mod schema;
    #[path = "../../../src/annotations/storage.rs"]
    #[rustfmt::skip]
    mod storage;

    pub use schema::{
        AnnotationFile, ArrowStyle, BackgroundAlignment, BackgroundSettings, BackgroundStyle,
        CanvasSize, Color, CropAspectRatio, FontSettings, FontStyle, NumberSize, NumberingStyle,
        ObfuscateMethod, Point, Rect, SerializableAnnotation, ShadowProfileSettings, TextAlignment,
        TextDecoration,
    };
    pub use storage::{
        annotations_exist, background_alignment_from_serializable,
        background_style_from_serializable, compute_image_hash,
        crop_aspect_ratio_from_serializable, delete_annotations, load_annotations,
        load_original_image, original_exists, save_annotations, serializable_to_action,
        AnnotationError, ImageSessionSnapshot,
    };
}
pub mod capture;
pub mod capture_overlay;
pub mod cloud;
#[path = "../../src/config.rs"]
pub mod config;
pub mod css_scale;
pub mod daemon;
#[path = "../../src/dither_field.rs"]
pub(crate) mod dither_field;
pub(crate) mod fill_slider;
pub mod gnome_integration;
#[path = "../../src/graceful_close.rs"]
#[rustfmt::skip]
pub mod graceful_close;
pub mod history;
#[cfg(feature = "rune-settings")]
mod hotkeys;
pub mod i18n;
pub mod icons;
pub mod image_editor;
pub mod onboarding;
pub mod platform;
#[path = "../../src/promo_slot.rs"]
pub mod promo_slot;
pub mod recording;
// Windows never reaches some of what the shared cards can show.
#[cfg(feature = "rune-cards")]
#[allow(dead_code)]
#[path = "../../src/rune_cards.rs"]
mod rune_cards;
#[cfg(feature = "rune-image-editor")]
#[path = "../../src/rune_terminate.rs"]
pub(crate) mod rune_terminate;
#[cfg(feature = "rune-image-editor")]
#[path = "../../src/rune_ui.rs"]
mod rune_ui;
pub mod settings;
pub mod studio_entitlement;
#[path = "../../src/studio_nudges.rs"]
#[rustfmt::skip]
pub mod studio_nudges;
#[path = "../../src/modal_clip.rs"]
mod modal_clip;
#[path = "../../src/studio_offer.rs"]
pub(crate) mod studio_offer;
#[path = "../../src/studio_trial.rs"]
pub mod studio_trial;
#[path = "../../src/studio_trial_toast.rs"]
pub(crate) mod studio_trial_toast;
#[path = "../../src/studio_upsell.rs"]
pub(crate) mod studio_upsell;
#[cfg(test)]
#[path = "../../src/test_support.rs"]
pub mod test_support;
#[path = "../../src/typography.rs"]
#[rustfmt::skip]
pub mod typography;
pub mod update;
pub mod update_ui;
pub mod usage_telemetry;
pub mod utils;
pub mod video_editor;
pub mod whats_new;
pub mod whats_new_window;
#[path = "../../src/studio_window.rs"]
#[rustfmt::skip]
pub mod studio_window;
