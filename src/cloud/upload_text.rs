//! Reading the text inside an uploaded image so Cloud can search it.
//!
//! This lives apart from the upload itself because the Windows settings
//! crate compiles the upload code without an OCR engine, and supplies its own
//! stub here instead.

use crate::ocr::DetectedTextRegion;

/// Lowest Tesseract confidence (0-100) a line needs before Cloud indexes it.
const MIN_UPLOAD_TEXT_CONFIDENCE: i32 = 60;

/// Most characters of a screenshot's text sent to Cloud.
const MAX_UPLOAD_TEXT_CHARS: usize = 20_000;

/// Start reading an uploaded image's text on a background thread.
///
/// Returns the thread's text handle, or None when the thread cannot start.
/// Builds without the Tesseract feature yield an empty list, so the thread
/// simply finishes without text.
pub(crate) fn start(
    bytes: &[u8],
    language: &str,
) -> Option<std::thread::JoinHandle<Option<String>>> {
    let bytes = bytes.to_vec();
    let language = language.to_string();
    std::thread::Builder::new()
        .name("cloud-upload-ocr".to_string())
        .spawn(move || {
            let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
            let regions = crate::ocr::extract_text_lines_for_naming(&image, &language).ok()?;
            upload_text_from_regions(regions)
        })
        .ok()
}

/// Turn OCR regions into the plain text Cloud indexes: lines it is confident
/// about, in reading order, capped at `MAX_UPLOAD_TEXT_CHARS`. None when no
/// usable line is left.
fn upload_text_from_regions(regions: Vec<DetectedTextRegion>) -> Option<String> {
    let mut lines: Vec<DetectedTextRegion> = regions
        .into_iter()
        .filter(|region| {
            region.confidence >= MIN_UPLOAD_TEXT_CONFIDENCE && !region.text.trim().is_empty()
        })
        .collect();
    lines.sort_by_key(|region| (region.bounds.y, region.bounds.x));

    let text = lines
        .iter()
        .map(|region| region.text.trim())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > MAX_UPLOAD_TEXT_CHARS {
        return Some(text.chars().take(MAX_UPLOAD_TEXT_CHARS).collect());
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_region(text: &str, x: i32, y: i32, confidence: i32) -> DetectedTextRegion {
        DetectedTextRegion {
            bounds: crate::ocr::BoundingBox {
                x,
                y,
                width: 40,
                height: 12,
            },
            text: text.to_string(),
            confidence,
        }
    }

    #[test]
    fn upload_text_drops_doubtful_and_blank_lines() {
        let text = upload_text_from_regions(vec![
            text_region("TOM Bil QCc", 10, 50, 31),
            text_region("   ", 10, 30, 95),
            text_region("Settings", 10, 10, 92),
            text_region("General", 10, 30, 60),
        ])
        .unwrap();

        assert_eq!(text, "Settings\nGeneral");
    }

    #[test]
    fn upload_text_orders_lines_by_position() {
        let text = upload_text_from_regions(vec![
            text_region("second row", 10, 40, 90),
            text_region("right", 120, 10, 90),
            text_region("left", 10, 10, 90),
        ])
        .unwrap();

        assert_eq!(text, "left\nright\nsecond row");
    }

    #[test]
    fn upload_text_is_none_without_usable_lines() {
        assert_eq!(upload_text_from_regions(Vec::new()), None);
        assert_eq!(
            upload_text_from_regions(vec![
                text_region("", 0, 0, 90),
                text_region("  ", 0, 20, 90),
                text_region("faint", 0, 40, 12),
            ]),
            None
        );
    }

    #[test]
    fn upload_text_caps_long_text_on_a_char_boundary() {
        // Three bytes per character, so a byte-wise cut would split one.
        let long = "\u{65e5}".repeat(MAX_UPLOAD_TEXT_CHARS);
        let text = upload_text_from_regions(vec![text_region(&long, 0, 0, 90)]).unwrap();

        assert_eq!(text.chars().count(), MAX_UPLOAD_TEXT_CHARS);
        assert!(text.chars().all(|ch| ch == '\u{65e5}'));
    }
}
