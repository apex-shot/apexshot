//! The shared image editor, attached to the Windows crate.
//!
//! Every module is the same source file the Linux binary compiles; only the
//! text-detection backend swaps to the Windows Runtime OCR implementation, and
//! platform-specific calls inside the shared files branch on `cfg(windows)`.

#[path = "../../../src/capture/editor/color.rs"]
pub(crate) mod color;
#[path = "../../../src/capture/editor/composition.rs"]
pub(crate) mod composition;
#[path = "../../../src/capture/editor/image_transform.rs"]
#[rustfmt::skip]
pub(crate) mod image_transform;
#[path = "../../../src/capture/editor/io_ops.rs"]
mod io_ops;
#[path = "../../../src/capture/editor/motion_project.rs"]
#[rustfmt::skip]
pub mod motion_project;
#[path = "../../../src/capture/editor/numbering_style.rs"]
#[rustfmt::skip]
#[allow(dead_code)]
pub mod numbering_style;
#[path = "../../../src/capture/editor/pen_weight.rs"]
#[rustfmt::skip]
#[allow(dead_code)]
mod pen_weight;
#[path = "../../../src/capture/editor/preferences.rs"]
pub mod preferences;
#[path = "../../../src/capture/editor/preprocess.rs"]
pub mod preprocess;
#[path = "../../../src/capture/editor/render/mod.rs"]
#[rustfmt::skip]
pub(crate) mod render;
#[path = "../../../src/capture/editor/selection.rs"]
mod selection;
#[path = "../../../src/capture/editor/state/mod.rs"]
mod state;
/// The "Made with ApexShot" mark painted over unlicensed Studio previews.
#[path = "../../../src/capture/editor/studio_watermark.rs"]
#[rustfmt::skip]
pub(crate) mod studio_watermark;
/// Windows Runtime OCR used by the text-aware highlighter.
#[cfg(target_os = "windows")]
#[path = "../../../src/capture/editor/ocr.rs"]
mod ocr;
/// Text region detection feeding the text-aware highlighter.
#[cfg(target_os = "windows")]
#[path = "../../../src/capture/editor/text_detect_windows.rs"]
#[allow(dead_code)]
mod text_detect;
#[cfg(not(target_os = "windows"))]
#[path = "../../../src/capture/editor/text_detect.rs"]
#[allow(dead_code)]
mod text_detect;
#[path = "../../../src/capture/editor/types.rs"]
pub mod types;
#[path = "../../../src/capture/editor/ui_support.rs"]
pub(crate) mod ui_support;
#[path = "../../../src/capture/editor/upscale.rs"]
pub(crate) mod upscale;
#[path = "../../../src/capture/editor/window/mod.rs"]
pub mod window;

#[cfg(feature = "rune-image-editor")]
#[path = "../../../src/capture/editor/rune_image_editor.rs"]
pub(crate) mod rune_image_editor;

pub use types::EditorError;
pub use window::{open_image_editor, open_image_editor_empty};

pub fn copy_file_uri_to_clipboard(path: &std::path::Path) -> Result<(), String> {
    io_ops::copy_uri_to_clipboard(path)
}
