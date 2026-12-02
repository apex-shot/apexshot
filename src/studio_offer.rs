//! The Studio price as the app states it.

/// The short price line, e.g. on the Studio page and purchase cards.
pub fn price_label() -> String {
    crate::i18n::t("$12 once")
}

/// The price sentence that leads the AI names trial-ended card.
pub fn ai_names_price_note() -> String {
    crate::i18n::t("$12 once. Studio also includes Motion export, Upscale, and Studio styles.")
}
