pub(crate) mod color;
pub(crate) mod composition;
pub(crate) mod image_transform;
mod io_ops;
pub mod motion_project;
#[allow(dead_code)]
pub mod numbering_style;
#[cfg(target_os = "windows")]
mod ocr;
#[allow(dead_code)]
mod pen_weight;
pub mod preferences;
pub mod preprocess;
pub(crate) mod render;
mod selection;
mod state;
/// The "Made with ApexShot" mark painted over unlicensed Studio previews.
pub(crate) mod studio_watermark;
#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
mod text_detect;
/// Windows Runtime OCR implementation of the same text-detection API.
#[cfg(target_os = "windows")]
#[path = "editor/text_detect_windows.rs"]
#[allow(dead_code)]
mod text_detect;
pub mod types;
pub(crate) mod ui_support;
pub(crate) mod upscale;
#[path = "editor/window/mod.rs"]
pub mod window;

#[cfg(feature = "rune-image-editor")]
#[path = "editor/rune_image_editor.rs"]
pub(crate) mod rune_image_editor;

pub use types::EditorError;
pub use window::open_image_editor;
pub use window::open_image_editor_empty;

pub fn copy_file_uri_to_clipboard(path: &std::path::Path) -> Result<(), String> {
    io_ops::copy_uri_to_clipboard(path)
}

#[cfg(test)]
#[path = "editor/tests.rs"]
mod tests;
