//! Whether a key combination is already taken, by another ApexShot action or by
//! the desktop.

use super::gnome::{is_gnome_desktop, parse_gsettings_list, run_gsettings};
use crate::config::AppConfig;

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

/// The ApexShot action bound to `combo` in `config`, by its binding name.
pub(crate) fn apexshot_owner(config: &AppConfig, combo: &Combo) -> Option<String> {
    super::config::hotkey_config_from_app_config(config)
        .bindings
        .into_iter()
        .enumerate()
        .find(|(_, binding)| Combo::parse(&binding.accelerator).as_ref() == Some(combo))
        .map(|(index, binding)| super::pretty_action_name(&binding, index))
}

/// The desktop's bindings and what each does. Only GNOME's can be read here.
pub(crate) fn desktop_bindings() -> Vec<(Combo, String)> {
    const SCHEMAS: [&str; 6] = [
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.shell.keybindings",
        "org.gnome.mutter.keybindings",
        "org.gnome.mutter.wayland.keybindings",
        "org.gnome.settings-daemon.plugins.media-keys",
        "org.gnome.shell.extensions.tiling-assistant",
    ];
    if !is_gnome_desktop() {
        return Vec::new();
    }
    let list = |schema: &str| {
        run_gsettings(&["list-recursively".into(), schema.into()]).unwrap_or_default()
    };
    let mut found = Vec::new();
    let mut custom = Vec::new();
    for schema in SCHEMAS {
        for line in list(schema).lines() {
            let Some((key, value)) = key_and_value(line) else {
                continue;
            };
            if key == "custom-keybindings" {
                custom = parse_gsettings_list(value);
            } else {
                found.extend(bound(value, &readable(key)));
            }
        }
    }
    // Other applications' shortcuts; ApexShot's own are checked from its settings.
    for path in custom.iter().filter(|path| !path.contains("/apexshot-")) {
        let lines = list(&super::gnome::gnome_binding_schema(path));
        let value_of = |wanted: &str| {
            lines
                .lines()
                .filter_map(key_and_value)
                .find(|(key, _)| *key == wanted)
                .and_then(|(_, value)| parse_gsettings_list(value).into_iter().next())
        };
        if let (Some(accel), Some(name)) = (value_of("binding"), value_of("name")) {
            found.extend(Combo::parse(&accel).map(|combo| (combo, name)));
        }
    }
    found
}

/// The key and value of a `list-recursively` line.
fn key_and_value(line: &str) -> Option<(&str, &str)> {
    let (_, rest) = line.split_once(' ')?;
    rest.split_once(' ')
}

/// The combinations a value binds, each under `name`.
fn bound(value: &str, name: &str) -> Vec<(Combo, String)> {
    parse_gsettings_list(value)
        .iter()
        .filter_map(|accel| Combo::parse(accel).map(|combo| (combo, name.to_string())))
        .collect()
}

/// `activate-window-menu` as `Activate window menu`.
fn readable(key: &str) -> String {
    let words = key.trim_end_matches("-static").replace('-', " ");
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + letters.as_str(),
        None => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_combination_reads_the_same_however_it_is_written() {
        let ours = Combo::parse("Ctrl+Alt+Print");
        assert_eq!(ours, Combo::parse("CTRL+ALT+PRINT"));
        assert_eq!(ours, Combo::parse("<Control><Alt>Print"));
        assert_eq!(
            Combo::parse("Shift+Super+PageUp"),
            Combo::parse("<Super><Shift>Page_Up")
        );
        assert_ne!(ours, Combo::parse("Ctrl+Print"));
        assert_eq!(Combo::parse(""), None);
    }

    #[test]
    fn a_listed_binding_is_read_with_a_readable_name() {
        let line = "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']";
        let (key, value) = key_and_value(line).unwrap();
        assert_eq!(
            bound(value, &readable(key)),
            [(
                Combo::parse("Alt+Space").unwrap(),
                "Activate window menu".to_string()
            )]
        );
    }
}
