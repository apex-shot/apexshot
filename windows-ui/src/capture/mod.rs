//! The slice of `crate::capture` the Windows editors need.
//!
//! The annotation document, state, render and window are the shared Linux
//! source files, attached here through `#[path]`.

pub mod editor;

#[path = "../../../src/capture/unsaved.rs"]
pub mod unsaved;

use image::codecs::jpeg::JpegEncoder;
use image::RgbImage;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Errors that can occur during image saving
#[derive(Debug, Error)]
pub enum SaveError {
    #[error("Failed to generate filename: {0}")]
    FilenameError(String),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("Image encoding error: {0}")]
    ImageError(#[from] image::ImageError),
}

pub type SaveResult<T> = Result<T, SaveError>;

/// Output image format
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg { quality: u8 },
    WebP,
}

impl ImageFormat {
    /// Get the file extension for this format
    pub fn extension(&self) -> &str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg { .. } => "jpg",
            ImageFormat::WebP => "webp",
        }
    }

    /// Map Settings → Screenshots → "Image format" onto a format.
    pub fn from_setting(value: &str) -> Self {
        match value {
            "JPEG" => ImageFormat::Jpeg { quality: 85 },
            "WebP" => ImageFormat::WebP,
            _ => ImageFormat::Png,
        }
    }

    /// Validate JPEG quality (1-100)
    pub fn validate_jpeg_quality(quality: u8) -> SaveResult<()> {
        if !(1..=100).contains(&quality) {
            return Err(SaveError::FilenameError(
                "JPEG quality must be between 1 and 100".into(),
            ));
        }
        Ok(())
    }
}

/// Configuration for saving captures
#[derive(Debug, Clone)]
pub struct SaveConfig {
    /// Output directory (defaults to XDG Pictures directory)
    pub output_dir: Option<PathBuf>,
    /// Image format to use
    pub format: ImageFormat,
    /// Whether to include cursor overlay
    pub include_cursor: bool,
    /// Optional prefix for filenames
    pub filename_prefix: Option<String>,
    /// Optional timestamp format (strftime-style)
    /// Default: "%Y-%m-%d_%H-%M-%S"
    pub timestamp_format: Option<String>,
}

impl Default for SaveConfig {
    fn default() -> Self {
        Self {
            output_dir: None,
            format: ImageFormat::Png,
            include_cursor: true,
            filename_prefix: None,
            timestamp_format: None,
        }
    }
}

impl SaveConfig {
    /// Create a new save config with the specified output directory
    pub fn with_output_dir<P: AsRef<Path>>(mut self, dir: P) -> Self {
        self.output_dir = Some(dir.as_ref().to_path_buf());
        self
    }

    /// Create a new save config with the specified format
    pub fn with_format(mut self, format: ImageFormat) -> Self {
        self.format = format;
        self
    }

    /// Create a new save config with cursor inclusion
    pub fn with_cursor(mut self, include: bool) -> Self {
        self.include_cursor = include;
        self
    }

    /// Create a new save config with a filename prefix
    pub fn with_prefix<S: Into<String>>(mut self, prefix: S) -> Self {
        self.filename_prefix = Some(prefix.into());
        self
    }

    /// Get the output directory, defaulting to XDG Pictures
    pub fn get_output_dir(&self) -> SaveResult<PathBuf> {
        if let Some(dir) = &self.output_dir {
            Ok(dir.clone())
        } else {
            dirs::picture_dir()
                .or_else(|| {
                    std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Pictures"))
                })
                .ok_or_else(|| {
                    SaveError::FilenameError("Could not determine Pictures directory".into())
                })
        }
    }
}

/// Generate a timestamped filename
pub(crate) fn generate_filename(config: &SaveConfig) -> String {
    let timestamp = if config.timestamp_format.is_some() {
        "custom".to_string()
    } else {
        chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
    };

    let prefix = config.filename_prefix.as_deref().unwrap_or("ApexShot");
    format!("{}-{}.{}", prefix, timestamp, config.format.extension())
}

/// Encode an RGB image as JPEG with an explicit quality (1–100).
///
/// `image::save_with_format` ignores quality; this uses `JpegEncoder` so the
/// configured quality actually affects the output.
fn encode_jpeg_rgb_to_path(rgb_image: &RgbImage, path: &Path, quality: u8) -> SaveResult<()> {
    ImageFormat::validate_jpeg_quality(quality)?;
    let file = std::fs::File::create(path)?;
    let mut writer = BufWriter::new(file);
    let mut encoder = JpegEncoder::new_with_quality(&mut writer, quality);
    encoder.encode(
        rgb_image.as_raw(),
        rgb_image.width(),
        rgb_image.height(),
        image::ColorType::Rgb8,
    )?;
    writer.flush()?;
    Ok(())
}

/// Write an existing capture to a destination the user picked.
///
/// This keeps the destination path exactly as chosen and converts the source
/// to `format`, so "Save as…" lands where the user pointed the file chooser.
pub fn save_image_to_path(
    source_path: &Path,
    destination: &Path,
    format: ImageFormat,
) -> SaveResult<()> {
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let image = image::open(source_path)?;
    match format {
        ImageFormat::Png => crate::utils::png_io::save_image(destination, &image)?,
        ImageFormat::Jpeg { quality } => {
            let rgb_image: RgbImage = image.into_rgb8();
            encode_jpeg_rgb_to_path(&rgb_image, destination, quality)?;
        }
        ImageFormat::WebP => image.save_with_format(destination, image::ImageFormat::WebP)?,
    }

    Ok(())
}

pub mod save_dialog {
    use super::SaveConfig;
    use std::path::PathBuf;

    pub fn save_dialog_folder(config: &crate::config::AppConfig) -> Option<PathBuf> {
        let configured = SaveConfig::default()
            .with_output_dir(&config.screenshot_export_location)
            .get_output_dir()
            .ok()
            .filter(|dir| dir.is_dir());
        configured.or_else(|| dirs::picture_dir().filter(|dir| dir.is_dir()))
    }
}
