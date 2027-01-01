//! The still's look: its background, frame, shadows and watermark, which undo
//! steps keep beside the annotations.

use super::EditorState;
use crate::capture::editor::types::{
    BackgroundAlignment, BackgroundStyle, CropAspectRatio, DrawColor, FrameStyle,
};
use crate::recording::editor::model::{MotionSceneShadow, MotionWatermark};

#[derive(Clone, PartialEq)]
#[cfg_attr(not(feature = "rune-image-editor"), allow(dead_code))]
pub(crate) struct Look {
    background_style: BackgroundStyle,
    background_padding: f64,
    background_insert: f64,
    auto_balance: bool,
    background_alignment: BackgroundAlignment,
    background_corner_radius: f64,
    background_aspect_ratio: CropAspectRatio,
    background_blur: f64,
    background_noise: f64,
    border_thickness: f64,
    border_color: DrawColor,
    frame_style: FrameStyle,
    shadow: (f64, f64, f64, f64),
    scene_shadow: MotionSceneShadow,
    watermark: MotionWatermark,
}

#[cfg_attr(not(feature = "rune-image-editor"), allow(dead_code))]
impl Look {
    pub(crate) fn of(editor: &EditorState) -> Self {
        Self {
            background_style: editor.background_style.clone(),
            background_padding: editor.background_padding,
            background_insert: editor.background_insert,
            auto_balance: editor.auto_balance,
            background_alignment: editor.background_alignment,
            background_corner_radius: editor.background_corner_radius,
            background_aspect_ratio: editor.background_aspect_ratio,
            background_blur: editor.background_blur,
            background_noise: editor.background_noise,
            border_thickness: editor.border_thickness,
            border_color: editor.border_color,
            frame_style: editor.frame_style,
            shadow: (
                editor.shadow_opacity,
                editor.shadow_blur,
                editor.shadow_offset_x,
                editor.shadow_offset_y,
            ),
            scene_shadow: editor.scene_shadow.clone(),
            watermark: editor.watermark.clone(),
        }
    }

    pub(crate) fn restore(&self, editor: &mut EditorState) {
        editor.background_style = self.background_style.clone();
        editor.background_padding = self.background_padding;
        editor.background_insert = self.background_insert;
        editor.auto_balance = self.auto_balance;
        editor.background_alignment = self.background_alignment;
        editor.background_corner_radius = self.background_corner_radius;
        editor.background_aspect_ratio = self.background_aspect_ratio;
        editor.background_blur = self.background_blur;
        editor.background_noise = self.background_noise;
        editor.border_thickness = self.border_thickness;
        editor.border_color = self.border_color;
        editor.frame_style = self.frame_style;
        (
            editor.shadow_opacity,
            editor.shadow_blur,
            editor.shadow_offset_x,
            editor.shadow_offset_y,
        ) = self.shadow;
        editor.scene_shadow = self.scene_shadow.clone();
        editor.watermark = self.watermark.clone();
    }
}
