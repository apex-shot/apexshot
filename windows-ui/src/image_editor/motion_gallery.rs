//! Motion's right-sidebar galleries: Camera, Fonts and Animations.
//!
//! The left Motion navigation opens the tool pages; these pages sit in the
//! right inspector the way the Linux Motion shell swaps its gallery between
//! the camera, font and animation pickers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Label, Orientation, ScrolledWindow, ToggleButton};

use super::sections;
use super::text_controls::font_families;
use super::timeline::Timeline;
use super::ui_support::px;
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionState, MotionTextAnimation, MAX_MOTION_ZOOM, MIN_MOTION_ZOOM,
};
use crate::video_editor::side_panel::FilledSlider;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CameraField {
    Scale,
    Yaw,
    Pitch,
    Roll,
    Perspective,
    X,
    Y,
}

impl CameraField {
    fn value(self, state: &MotionState) -> f64 {
        let segment = state.selected_segment();
        match self {
            Self::Scale => segment.map_or(2.0, |segment| segment.to.scale),
            Self::Yaw => segment.map_or(0.0, |segment| segment.to.rotation_y),
            Self::Pitch => segment.map_or(0.0, |segment| segment.to.rotation_x),
            Self::Roll => segment.map_or(0.0, |segment| segment.to.rotation_z),
            Self::Perspective => state.perspective_intensity * 100.0,
            Self::X => segment.map_or(0.0, |segment| segment.to.pos_x * 1000.0),
            Self::Y => segment.map_or(0.0, |segment| segment.to.pos_y * 1000.0),
        }
    }

    fn apply(self, state: &mut MotionState, value: f64) {
        match self {
            Self::Scale => state.set_selected_end_scale(value),
            Self::Yaw => state.set_selected_end_yaw(value),
            Self::Pitch => state.set_selected_end_pitch(value),
            Self::Roll => state.set_selected_end_roll(value),
            Self::Perspective => state.set_selected_perspective(value / 100.0),
            Self::X => state.set_selected_end_pos_x(value / 1000.0),
            Self::Y => state.set_selected_end_pos_y(value / 1000.0),
        }
    }
}

pub(super) struct MotionGallery {
    pub(super) camera: GtkBox,
    pub(super) fonts: GtkBox,
    camera_sliders: Vec<(CameraField, FilledSlider)>,
    font_buttons: Vec<(String, ToggleButton)>,
    animation_buttons: Vec<(MotionTextAnimation, ToggleButton)>,
    syncing: Rc<Cell<bool>>,
    font_group: Rc<RefCell<Option<ToggleButton>>>,
    animation_group: Rc<RefCell<Option<ToggleButton>>>,
}

impl MotionGallery {
    pub(super) fn build(scale: f64) -> Self {
        let syncing = Rc::new(Cell::new(false));
        let camera = GtkBox::new(Orientation::Vertical, px(8.0, scale));
        camera.add_css_class("image-editor-inspector-body");
        camera.add_css_class("image-editor-appearance-pages");
        let camera_card = sections::section_card("Camera", scale);
        let mut camera_sliders = Vec::new();
        for (field, label, range, suffix) in [
            (
                CameraField::Scale,
                "Scale",
                (MIN_MOTION_ZOOM, MAX_MOTION_ZOOM, 2.0, 0.1, 1),
                "x",
            ),
            (
                CameraField::Yaw,
                "Yaw",
                (-24.0, 24.0, 0.0, 1.0, 0),
                "\u{00b0}",
            ),
            (
                CameraField::Pitch,
                "Pitch",
                (-24.0, 24.0, 0.0, 1.0, 0),
                "\u{00b0}",
            ),
            (
                CameraField::Roll,
                "Roll",
                (-24.0, 24.0, 0.0, 1.0, 0),
                "\u{00b0}",
            ),
            (
                CameraField::Perspective,
                "Perspective",
                (0.0, 100.0, 18.0, 1.0, 0),
                "%",
            ),
            (CameraField::X, "X", (-1000.0, 1000.0, 0.0, 10.0, 0), ""),
            (CameraField::Y, "Y", (-1000.0, 1000.0, 0.0, 10.0, 0), ""),
        ] {
            let slider = FilledSlider::new(
                &t(label),
                range.0,
                range.1,
                range.2,
                range.3,
                range.4,
                scale,
            )
            .with_suffix(suffix);
            camera_card.append(&slider.widget());
            camera_sliders.push((field, slider));
        }
        camera.append(&camera_card);

        let fonts = GtkBox::new(Orientation::Vertical, px(8.0, scale));
        fonts.add_css_class("image-editor-inspector-body");
        fonts.add_css_class("image-editor-appearance-pages");
        let fonts_card = sections::section_card("Fonts", scale);
        let font_list = GtkBox::new(Orientation::Vertical, px(4.0, scale));
        let font_group: Rc<RefCell<Option<ToggleButton>>> = Rc::new(RefCell::new(None));
        let mut font_buttons = Vec::new();
        for family in font_families() {
            let button = ToggleButton::with_label(&family);
            button.add_css_class("image-editor-font-tile");
            button.set_has_frame(false);
            button.set_halign(Align::Fill);
            {
                let group = font_group.borrow();
                if let Some(first) = group.as_ref() {
                    button.set_group(Some(first));
                }
            }
            if font_group.borrow().is_none() {
                *font_group.borrow_mut() = Some(button.clone());
            }
            font_list.append(&button);
            font_buttons.push((family, button));
        }
        let font_scroll = ScrolledWindow::new();
        font_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        font_scroll.set_propagate_natural_height(true);
        font_scroll.set_max_content_height(px(420.0, scale));
        font_scroll.set_child(Some(&font_list));
        fonts_card.append(&font_scroll);
        fonts.append(&fonts_card);

        let animations_card = sections::section_card("Animations", scale);
        let animation_grid = gtk4::Grid::new();
        animation_grid.set_column_homogeneous(true);
        animation_grid.set_column_spacing(px(6.0, scale) as u32);
        animation_grid.set_row_spacing(px(6.0, scale) as u32);
        let animation_group: Rc<RefCell<Option<ToggleButton>>> = Rc::new(RefCell::new(None));
        let mut animation_buttons = Vec::new();
        for (index, animation) in MotionTextAnimation::ALL.iter().enumerate() {
            let button = ToggleButton::with_label(animation.label());
            button.add_css_class("image-editor-animation-tile");
            button.set_has_frame(false);
            {
                let group = animation_group.borrow();
                if let Some(first) = group.as_ref() {
                    button.set_group(Some(first));
                }
            }
            if animation_group.borrow().is_none() {
                *animation_group.borrow_mut() = Some(button.clone());
            }
            animation_grid.attach(&button, (index % 3) as i32, (index / 3) as i32, 1, 1);
            animation_buttons.push((*animation, button));
        }
        animations_card.append(&animation_grid);
        fonts.append(&animations_card);

        Self {
            camera,
            fonts,
            camera_sliders,
            font_buttons,
            animation_buttons,
            syncing,
            font_group,
            animation_group,
        }
    }

    pub(super) fn bind(&self, timeline: &Rc<Timeline>) {
        for (field, slider) in &self.camera_sliders {
            let field = *field;
            slider.on_change({
                let timeline = Rc::downgrade(timeline);
                let syncing = self.syncing.clone();
                Rc::new(move |value| {
                    if syncing.get() {
                        return;
                    }
                    if let Some(timeline) = timeline.upgrade() {
                        timeline.edit_motion(|state| field.apply(state, value), false);
                    }
                })
            });
        }
        for (family, button) in &self.font_buttons {
            let family = family.clone();
            button.connect_toggled({
                let timeline = Rc::downgrade(timeline);
                let syncing = self.syncing.clone();
                move |button| {
                    if syncing.get() || !button.is_active() {
                        return;
                    }
                    if let Some(timeline) = timeline.upgrade() {
                        timeline.edit_motion(
                            |state| state.set_selected_text_font_family(family.clone()),
                            false,
                        );
                    }
                }
            });
        }
        for (animation, button) in &self.animation_buttons {
            let animation = *animation;
            button.connect_toggled({
                let timeline = Rc::downgrade(timeline);
                let syncing = self.syncing.clone();
                move |button| {
                    if syncing.get() || !button.is_active() {
                        return;
                    }
                    if let Some(timeline) = timeline.upgrade() {
                        timeline.edit_motion(
                            |state| state.set_selected_text_animation(animation),
                            false,
                        );
                    }
                }
            });
        }
    }

    pub(super) fn sync(&self, state: &MotionState) {
        self.syncing.set(true);
        for (field, slider) in &self.camera_sliders {
            slider.set_value(field.value(state));
        }
        if let Some(segment) = state.selected_text_segment() {
            for (family, button) in &self.font_buttons {
                button.set_active(family == &segment.format.font_family);
            }
            for (animation, button) in &self.animation_buttons {
                button.set_active(*animation == segment.animation);
            }
        } else if let Some(first) = self.font_group.borrow().as_ref() {
            first.set_active(false);
        }
        self.syncing.set(false);
        let _ = &self.animation_group;
    }
}
