use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::color::{
    draw_color_to_rgba_u8, DEFAULT_COLOR_INDEX, DEFAULT_FOCUS_INTENSITY, DEFAULT_OBFUSCATE_AMOUNT,
    DRAW_COLORS, STROKE_WIDTH, TEXT_SIZE,
};
use super::numbering_style::{NumberSize, NumberingStyle};
use super::pen_weight::{HighlighterMode, PenWeight};
use super::state::EditorState;
use super::types::{
    ArrowStyle, BackgroundAlignment, CropAspectRatio, DrawColor, FontStyle, ObfuscateMethod,
    TextAlignment, TextShapeKind, Tool,
};

const PREFS_FILE: &str = "editor_prefs.yml";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct PersistedColor {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPreferences {
    tool: Tool,
    color: PersistedColor,
    stroke_size: f64,
    text_size: f64,
    text_font_family: String,
    text_shape: TextShapeKind,
    text_style: FontStyle,
    text_alignment: TextAlignment,
    obfuscate_method: ObfuscateMethod,
    obfuscate_pixelate_amount: f64,
    obfuscate_blur_amount: f64,
    focus_intensity: f64,
    arrow_style: ArrowStyle,
    /// Persisted for file compatibility; never applied back to the editor
    /// state. Padding comes from the image's own sidecar (0px for a fresh
    /// image), not from the global preferences.
    background_padding: f64,
    background_insert: f64,
    auto_balance: bool,
    background_alignment: BackgroundAlignment,
    background_corner_radius: f64,
    background_aspect_ratio: CropAspectRatio,
    highlighter_mode: HighlighterMode,
    pen_weight: PenWeight,
    numbering_style: NumberingStyle,
    numbering_start: u32,
    number_size: NumberSize,
    number_pointer: bool,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        let color = DRAW_COLORS[DEFAULT_COLOR_INDEX];
        let (r, g, b, a) = draw_color_to_rgba_u8(color);
        Self {
            tool: Tool::Background,
            color: PersistedColor { r, g, b, a },
            stroke_size: STROKE_WIDTH,
            text_size: TEXT_SIZE,
            text_font_family: String::from("Sans"),
            text_shape: TextShapeKind::default(),
            text_style: FontStyle::Normal,
            text_alignment: TextAlignment::Left,
            obfuscate_method: ObfuscateMethod::Pixelate,
            obfuscate_pixelate_amount: DEFAULT_OBFUSCATE_AMOUNT,
            obfuscate_blur_amount: DEFAULT_OBFUSCATE_AMOUNT,
            focus_intensity: DEFAULT_FOCUS_INTENSITY,
            arrow_style: ArrowStyle::Standard,
            background_padding: 0.0,
            background_insert: 0.0,
            auto_balance: false,
            background_alignment: BackgroundAlignment::Center,
            background_corner_radius: 18.0,
            background_aspect_ratio: CropAspectRatio::FourThree,
            highlighter_mode: HighlighterMode::default(),
            pen_weight: PenWeight::default(),
            numbering_style: NumberingStyle::default(),
            numbering_start: 1,
            number_size: NumberSize::default(),
            number_pointer: true,
        }
    }
}

impl EditorPreferences {
    pub fn from_state(state: &EditorState) -> Self {
        let (r, g, b, a) = draw_color_to_rgba_u8(state.selected_color);
        Self {
            tool: state.selected_tool,
            color: PersistedColor { r, g, b, a },
            stroke_size: state.stroke_size,
            text_size: state.text_size,
            text_font_family: state.text_font_family.clone(),
            text_shape: state.text_shape,
            text_style: state.text_style,
            text_alignment: state.text_alignment,
            obfuscate_method: state.obfuscate_method,
            obfuscate_pixelate_amount: state.obfuscate_pixelate_amount,
            obfuscate_blur_amount: state.obfuscate_blur_amount,
            focus_intensity: state.focus_intensity,
            arrow_style: state.arrow_style,
            background_padding: state.background_padding,
            background_insert: state.background_insert,
            auto_balance: state.auto_balance,
            background_alignment: state.background_alignment,
            background_corner_radius: state.background_corner_radius,
            background_aspect_ratio: state.background_aspect_ratio,
            highlighter_mode: state.highlighter_mode,
            pen_weight: state.pen_weight,
            numbering_style: state.numbering_style,
            numbering_start: state.numbering_start,
            number_size: state.number_size,
            number_pointer: state.number_pointer,
        }
    }

    pub fn apply_to_state(&self, state: &mut EditorState) {
        state.set_tool_without_rebuild(self.tool);
        state.selected_color = DrawColor::new(
            self.color.r as f64 / 255.0,
            self.color.g as f64 / 255.0,
            self.color.b as f64 / 255.0,
            self.color.a as f64 / 255.0,
        );
        state.stroke_size = self.stroke_size;
        state.text_size = self.text_size;
        state.text_font_family = self.text_font_family.clone();
        state.text_shape = self.text_shape;
        state.text_style = self.text_style;
        state.text_alignment = self.text_alignment;
        state.obfuscate_method = self.obfuscate_method;
        state.obfuscate_pixelate_amount = self.obfuscate_pixelate_amount;
        state.obfuscate_blur_amount = self.obfuscate_blur_amount;
        state.focus_intensity = self.focus_intensity;
        state.arrow_style = self.arrow_style;
        // The global prefs padding is never applied back: a fresh image opens
        // at 0px and a reopened image restores its own sidecar padding.
        state.background_padding = 0.0;
        state.background_insert = self.background_insert;
        state.auto_balance = self.auto_balance;
        state.background_alignment = self.background_alignment;
        state.background_corner_radius = self.background_corner_radius;
        // `Original` was the implicit default before the canvas ratios were
        // exposed, so it cannot be told apart from a deliberate choice in an
        // older preferences file. Treat it as "no preference" for the next
        // import instead of silently restoring the old native canvas. A
        // project's own sidecar is applied afterwards and can still restore
        // `Original` explicitly.
        state.background_aspect_ratio = match self.background_aspect_ratio {
            CropAspectRatio::Original => CropAspectRatio::FourThree,
            ratio => ratio,
        };
        state.highlighter_mode = self.highlighter_mode;
        state.pen_weight = self.pen_weight;
        state.numbering_style = self.numbering_style;
        state.numbering_start = self.numbering_start;
        state.number_size = self.number_size;
        state.number_pointer = self.number_pointer;
    }
}

pub fn editor_prefs_path() -> Option<PathBuf> {
    let mut path = dirs::config_dir()?;
    path.push("apexshot");
    path.push(PREFS_FILE);
    Some(path)
}

pub fn load_editor_prefs() -> EditorPreferences {
    let Some(path) = editor_prefs_path() else {
        return EditorPreferences::default();
    };

    let Ok(raw) = std::fs::read_to_string(path) else {
        return EditorPreferences::default();
    };

    serde_yml::from_str::<EditorPreferences>(&raw).unwrap_or_default()
}

pub fn save_editor_prefs(prefs: &EditorPreferences) {
    let Some(path) = editor_prefs_path() else {
        return;
    };

    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }

    let Ok(raw) = serde_yml::to_string(prefs) else {
        return;
    };

    let _ = std::fs::write(path, raw);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn default_prefs_match_editor_state_defaults() {
        let prefs = EditorPreferences::default();
        let state = EditorState::new(RgbaImage::new(10, 10));

        assert_eq!(prefs.tool, state.selected_tool);
        assert!((prefs.stroke_size - state.stroke_size).abs() < f64::EPSILON);
        assert!((prefs.text_size - state.text_size).abs() < f64::EPSILON);
        assert_eq!(prefs.text_font_family, state.text_font_family);
        assert_eq!(prefs.obfuscate_method, state.obfuscate_method);
        assert_eq!(prefs.arrow_style, state.arrow_style);
        assert!((prefs.background_padding - state.background_padding).abs() < f64::EPSILON);
        assert_eq!(prefs.background_alignment, state.background_alignment);
        assert_eq!(prefs.background_aspect_ratio, CropAspectRatio::FourThree);
        // The new-import default lives in preferences; a bare state still
        // starts at the explicit native canvas.
        let mut applied = EditorState::new(RgbaImage::new(10, 10));
        prefs.apply_to_state(&mut applied);
        assert_eq!(
            prefs.background_aspect_ratio,
            applied.background_aspect_ratio
        );
        assert_eq!(prefs.highlighter_mode, state.highlighter_mode);
        assert_eq!(prefs.pen_weight, state.pen_weight);
        assert_eq!(prefs.numbering_style, state.numbering_style);
        assert_eq!(prefs.number_size, state.number_size);
    }

    #[test]
    fn old_implicit_original_does_not_restore_into_the_next_import() {
        let mut state = EditorState::new(RgbaImage::new(10, 10));
        let mut prefs = EditorPreferences {
            background_aspect_ratio: CropAspectRatio::Original,
            ..EditorPreferences::default()
        };

        prefs.apply_to_state(&mut state);
        assert_eq!(
            state.background_aspect_ratio,
            CropAspectRatio::FourThree,
            "an old preferences file cannot force the native canvas onto a new import"
        );

        prefs.background_aspect_ratio = CropAspectRatio::SixteenNine;
        prefs.apply_to_state(&mut state);
        assert_eq!(state.background_aspect_ratio, CropAspectRatio::SixteenNine);
    }

    #[test]
    fn restored_crop_tool_has_immediately_adjustable_bounds() {
        let prefs = EditorPreferences {
            tool: Tool::Crop,
            ..EditorPreferences::default()
        };
        let mut state = EditorState::new(RgbaImage::new(80, 60));
        prefs.apply_to_state(&mut state);
        let rect = state.crop_rect.expect("visible crop selection");
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (0, 0, 80, 60));
        assert_eq!(state.selected_tool, Tool::Crop);
    }

    #[test]
    fn saved_padding_never_restores_into_the_next_editor_open() {
        let mut state = EditorState::new(RgbaImage::new(10, 10));
        let mut prefs = EditorPreferences {
            background_padding: 96.0,
            ..EditorPreferences::default()
        };

        prefs.apply_to_state(&mut state);
        assert!((state.background_padding).abs() < f64::EPSILON);

        prefs.background_padding = 60.0;
        prefs.apply_to_state(&mut state);
        assert!((state.background_padding).abs() < f64::EPSILON);
    }

    #[test]
    fn round_trip_apply_and_extract() {
        let mut state = EditorState::new(RgbaImage::new(10, 10));
        state.selected_tool = Tool::Arrow;
        state.stroke_size = 7.0;
        state.text_size = 32.0;
        state.text_font_family = String::from("Monospace");
        state.obfuscate_method = ObfuscateMethod::Blur;
        state.arrow_style = ArrowStyle::Curved;
        state.background_padding = 40.0;
        state.background_corner_radius = 0.0;
        state.pen_weight = PenWeight::Large;
        state.numbering_style = NumberingStyle::Uppercase;
        state.numbering_start = 5;
        state.number_size = NumberSize::Large;

        let prefs = EditorPreferences::from_state(&state);

        let mut restored = EditorState::new(RgbaImage::new(10, 10));
        prefs.apply_to_state(&mut restored);

        assert_eq!(restored.selected_tool, Tool::Arrow);
        assert!((restored.stroke_size - 7.0).abs() < f64::EPSILON);
        assert!((restored.text_size - 32.0).abs() < f64::EPSILON);
        assert_eq!(restored.text_font_family, "Monospace");
        assert_eq!(restored.obfuscate_method, ObfuscateMethod::Blur);
        assert_eq!(restored.arrow_style, ArrowStyle::Curved);
        // Extracted, but deliberately not applied back: the Background tool
        // always opens at 0px.
        assert!((prefs.background_padding - 40.0).abs() < f64::EPSILON);
        assert!((restored.background_padding).abs() < f64::EPSILON);
        assert!((restored.background_corner_radius - 0.0).abs() < f64::EPSILON);
        assert_eq!(restored.pen_weight, PenWeight::Large);
        assert_eq!(restored.numbering_style, NumberingStyle::Uppercase);
        assert_eq!(restored.numbering_start, 5);
        assert_eq!(restored.number_size, NumberSize::Large);
    }

    #[test]
    fn serde_round_trip() {
        let mut state = EditorState::new(RgbaImage::new(10, 10));
        state.selected_tool = Tool::Pen;
        state.stroke_size = 4.0;
        state.focus_intensity = 75.0;

        let prefs = EditorPreferences::from_state(&state);
        let yaml = serde_yml::to_string(&prefs).unwrap();
        let deserialized: EditorPreferences = serde_yml::from_str(&yaml).unwrap();

        assert_eq!(deserialized.tool, Tool::Pen);
        assert!((deserialized.stroke_size - 4.0).abs() < f64::EPSILON);
        assert!((deserialized.focus_intensity - 75.0).abs() < f64::EPSILON);
    }

    #[test]
    fn serde_with_missing_fields_uses_defaults() {
        let yaml = "tool: Text\ntext_size: 48.0\n";
        let prefs: EditorPreferences = serde_yml::from_str(yaml).unwrap();

        assert_eq!(prefs.tool, Tool::Text);
        assert!((prefs.text_size - 48.0).abs() < f64::EPSILON);
        assert!((prefs.stroke_size - STROKE_WIDTH).abs() < f64::EPSILON);
        assert_eq!(prefs.arrow_style, ArrowStyle::Standard);
    }
}
