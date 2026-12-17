use gtk4::{Box as GtkBox, Button, DrawingArea, Label, TextView, ToggleButton};
use std::cell::Cell;
use std::rc::Rc;

use crate::recording::editor::model::{
    MotionEffectTransformTiming, MotionTextAlignment, MotionTextAnimation,
    MotionTextCoordinateSpace, MotionTextScope,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;

use super::anchor_pad::MotionAnchorPad;
use super::controls::hierarchy::MotionHierarchy;
use super::position_pad::MotionPositionPad;
use super::text_pad::MotionTextPad;
use super::typography::{MotionFontPicker, MotionTextColorPicker};
use super::word_styler::MotionWordStyler;

pub(in crate::capture::editor::window) struct MotionModeParts {
    pub shell: MotionModeShellParts,
    pub timeline: MotionTimelineParts,
    pub panels: MotionPanelParts,
    pub shared: MotionSharedControlParts,
    pub text: MotionTextControlParts,
    pub transform: MotionTransformControlParts,
}

pub(in crate::capture::editor::window) struct MotionModeShellParts {
    pub static_toolbar: GtkBox,
    pub static_btn: Button,
    pub motion_btn: Button,
    pub preview: DrawingArea,
    pub page: GtkBox,
    pub confirm_overlay: GtkBox,
    pub frame_btn: Button,
}

pub(in crate::capture::editor::window) struct MotionTimelineParts {
    pub play_btn: Button,
    pub skip_back: Button,
    pub skip_forward: Button,
    pub undo_btn: Button,
    pub redo_btn: Button,
    pub playhead_clock: Label,
    pub duration_clock: Label,
    #[allow(dead_code)]
    pub timeline_card: GtkBox,
    pub ruler: DrawingArea,
    pub source_track: DrawingArea,
    pub motion_track: DrawingArea,
    pub text_track: DrawingArea,
    pub playhead_overlay: DrawingArea,
    pub hover_playhead: DrawingArea,
    pub playhead_hovered: Rc<Cell<bool>>,
}

pub(in crate::capture::editor::window) struct MotionPanelParts {
    pub inspector: GtkBox,
    pub appearance_inspector: GtkBox,
    pub text_inspector: GtkBox,
}

pub(in crate::capture::editor::window) struct MotionSharedControlParts {
    pub duration_slider: FillSlider,
    pub duration_value: Label,
    pub blur_slider: FillSlider,
    pub blur_value: Label,
    pub blur_shutter_slider: FillSlider,
    pub blur_shutter_value: Label,
    pub clip_hint: Label,
    pub inspector_syncing: Rc<Cell<bool>>,
}

pub(in crate::capture::editor::window) struct MotionTextControlParts {
    pub gallery: super::super::font_previews::Gallery,
    pub pages: gtk4::Stack,
    pub phase_buttons: Vec<(u8, ToggleButton)>,
    pub text_drag: Rc<Cell<Option<super::super::motion_render::TextDrag>>>,
    pub text_phase: Rc<Cell<u8>>,
    pub text_mirror_row: GtkBox,
    pub text_mirror_switch: gtk4::CheckButton,
    pub text_title: Label,
    pub text_empty_box: GtkBox,
    pub text_editor_box: GtkBox,
    pub text_add_btn: Button,
    pub text_views: Vec<TextView>,
    pub text_new_btn: Button,
    pub text_pos_pad: MotionTextPad,
    pub text_pos_readout: Label,
    pub text_attach_buttons: Vec<(MotionTextCoordinateSpace, ToggleButton)>,
    pub text_word_styler: MotionWordStyler,
    pub text_font_picker: MotionFontPicker,
    pub text_bold_btn: ToggleButton,
    pub text_italic_btn: ToggleButton,
    pub text_color_picker: MotionTextColorPicker,
    pub text_opacity_slider: FillSlider,
    pub text_alignment_buttons: Vec<(MotionTextAlignment, ToggleButton)>,
    pub text_width_slider: FillSlider,
    pub text_width_auto_btn: Button,
    pub text_gap_slider: FillSlider,
    pub text_anchor_buttons: Vec<ToggleButton>,
    pub text_direction_buttons: Vec<ToggleButton>,
    pub text_size_slider: FillSlider,
    pub text_size_all_slider: FillSlider,
    pub text_weight_buttons: Vec<(u16, ToggleButton)>,
    pub text_size_value: Label,
    pub text_color_swatches: Vec<([f64; 3], Button)>,
    pub text_line_spacing_slider: FillSlider,
    pub text_letter_spacing_slider: FillSlider,
    pub text_rotation_slider: FillSlider,
    pub text_outline_slider: FillSlider,
    pub text_shadow_btn: ToggleButton,
    pub text_anim_buttons: Vec<(u8, MotionTextAnimation, ToggleButton)>,
    pub text_scope_box: GtkBox,
    pub text_scope_buttons: Vec<(MotionTextScope, ToggleButton)>,
    pub text_transition_slider: FillSlider,
    pub text_typewriter_box: GtkBox,
    pub text_typewriter_slider: FillSlider,
}

pub(in crate::capture::editor::window) struct MotionTransformControlParts {
    pub camera_panel: GtkBox,
    pub clip_box: GtkBox,
    pub hierarchy: MotionHierarchy,
    pub motion_add_btn: Button,
    pub scale_slider: FillSlider,
    pub intensity_slider: FillSlider,
    pub intensity_value: Label,
    pub anchor_pad: MotionAnchorPad,
    pub yaw_slider: FillSlider,
    pub yaw_value: Label,
    pub pitch_slider: FillSlider,
    pub pitch_value: Label,
    pub roll_slider: FillSlider,
    pub roll_value: Label,
    pub perspective_slider: FillSlider,
    pub perspective_value: Label,
    pub position_pad: MotionPositionPad,
    pub pos_x_slider: FillSlider,
    pub pos_x_value: Label,
    pub pos_y_slider: FillSlider,
    pub pos_y_value: Label,
    pub ease_slider: FillSlider,
    pub ease_value: Label,
    pub timing_kind_buttons: Vec<(MotionEffectTransformTiming, ToggleButton)>,
    pub fit_duration: ToggleButton,
}
