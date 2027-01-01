//! A key combination, compared however it was written.

/// A combination, however it was written: `Ctrl+Alt+R`, `CTRL+ALT+R` or
/// `<Control><Alt>r`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Combo {
    ctrl: bool,
    alt: bool,
    shift: bool,
    logo: bool,
    key: String,
}

impl Combo {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let mut combo = Self::default();
        let spelled = raw.trim().replace('<', "").replace('>', "+");
        for part in spelled.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "primary" => combo.ctrl = true,
                "alt" | "mod1" => combo.alt = true,
                "shift" => combo.shift = true,
                "super" | "meta" | "mod4" => combo.logo = true,
                key => {
                    combo.key = match key.replace(['_', ' '], "").as_str() {
                        "esc" => "escape".into(),
                        "printscreen" => "print".into(),
                        other => other.into(),
                    }
                }
            }
        }
        (!combo.key.is_empty()).then_some(combo)
    }
}
