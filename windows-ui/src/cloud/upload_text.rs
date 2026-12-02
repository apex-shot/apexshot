//! The Windows settings crate has no OCR engine, so an upload sends no text.

/// No OCR engine here, so an upload sends no text.
pub(crate) fn start(
    _bytes: &[u8],
    _language: &str,
) -> Option<std::thread::JoinHandle<Option<String>>> {
    None
}
