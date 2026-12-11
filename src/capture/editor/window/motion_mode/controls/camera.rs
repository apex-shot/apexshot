use super::super::super::static_transform_preview::{
    transform_layouts_section, CardTexture, TransformMode, TransformPreview,
};
use super::{MotionModeParts, MotionSession, Redraw, RequestLivePreview, RequestTransitionPreview};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionSegment, MotionTransform, MAX_MOTION_ZOOM, MIN_MOTION_ZOOM,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;
use gtk4::{prelude::*, Box as GtkBox, Button, Label, Orientation, ToggleButton};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Enter,
    Layout,
    Exit,
}

impl Stage {
    fn pose(self, clip: &MotionSegment) -> MotionTransform {
        match self {
            Self::Enter => clip.entry_pose.unwrap_or(clip.from),
            Self::Layout => clip.to,
            Self::Exit => clip.exit_pose.unwrap_or_default(),
        }
    }

    fn time(self, clip: &MotionSegment) -> f64 {
        let duration = clip.duration().min(clip.timing.transition_duration);
        match self {
            Self::Enter => clip.start + 0.00001,
            Self::Layout if clip.exit_pose.is_some() => clip.start + duration * 0.5,
            _ => clip.start + duration,
        }
        .min(clip.end)
    }
}

#[derive(Clone)]
pub(super) struct Camera {
    pad: TransformPreview,
    zoom: FillSlider,
    roll: FillSlider,
    reset: Button,
    stage: Rc<Cell<Stage>>,
    stages: Vec<(Stage, ToggleButton, Label)>,
    syncing: Rc<Cell<bool>>,
}

impl Camera {
    pub(super) fn new(parts: &MotionModeParts, session: &MotionSession) -> Self {
        let source = session.source_state.borrow();
        let state = source
            .as_ref()
            .expect("motion host installed with image state");
        let texture = CardTexture::new(session, true);
        let pad = TransformPreview::new(state, texture.clone());
        let root = &parts.transform.camera_panel;
        root.add_css_class("editor-inspector-placeholder-shell");
        let zoom =
            FillSlider::new_with_value_text(&t("Zoom"), |v, _, _| format!("{:.0}%", v * 100.0));
        zoom.set_range(MIN_MOTION_ZOOM, MAX_MOTION_ZOOM);
        zoom.set_increments(0.01, 0.1);
        zoom.set_value(1.0);
        let (_, _, roll) = super::super::widgets::angle_slider_row(&t("Rotation"), 0.0);
        let modes = GtkBox::new(Orientation::Horizontal, 2);
        modes.set_homogeneous(true);
        modes.add_css_class("editor-transform-mode-row");
        modes.set_hexpand(true);
        let mut first: Option<ToggleButton> = None;
        for mode in [TransformMode::Zoom, TransformMode::Tilt] {
            let button = ToggleButton::with_label(&t(mode.label()));
            button.add_css_class("editor-transform-mode");
            if let Some(first) = &first {
                button.set_group(Some(first));
            } else {
                first = Some(button.clone());
            }
            button.connect_toggled({
                let pad = pad.clone();
                let zoom = zoom.widget();
                let roll = roll.widget();
                move |button| {
                    if button.is_active() {
                        pad.set_mode(mode);
                        zoom.set_visible(mode == TransformMode::Zoom);
                        roll.set_visible(mode == TransformMode::Tilt);
                    }
                }
            });
            modes.append(&button);
            button.set_active(mode == TransformMode::Zoom);
        }
        let reset = Button::from_icon_name("edit-undo-symbolic");
        reset.set_tooltip_text(Some(&t("Reset this pose")));
        reset.add_css_class("editor-transform-mode");
        let header = GtkBox::new(Orientation::Horizontal, 8);
        header.append(&modes);
        header.append(&reset);
        root.append(&header);
        root.append(&pad.widget());
        root.append(&zoom.widget());
        root.append(&roll.widget());
        let layouts = transform_layouts_section(state, &texture, {
            let pad = pad.clone();
            Rc::new(move |pose| pad.emit(pose))
        });
        root.append(&layouts);

        let row = GtkBox::new(Orientation::Horizontal, 0);
        row.set_homogeneous(true);
        row.add_css_class("editor-border-corner-row");
        let mut stages = Vec::new();
        let mut first: Option<ToggleButton> = None;
        for (stage, name) in [
            (Stage::Enter, "Enter"),
            (Stage::Layout, "Layouts"),
            (Stage::Exit, "Exit"),
        ] {
            let button = ToggleButton::new();
            button.add_css_class("editor-border-corner-option");
            let contents = GtkBox::new(Orientation::Vertical, 3);
            let icon = Label::new(Some(if stage == Stage::Layout { "2" } else { "⊘" }));
            contents.append(&icon);
            contents.append(&Label::new(Some(&t(name))));
            button.set_child(Some(&contents));
            if let Some(first) = &first {
                button.set_group(Some(first));
            } else {
                first = Some(button.clone());
            }
            button.set_active(stage == Stage::Layout);
            row.append(&button);
            stages.push((stage, button, icon));
        }
        let inspector = &parts.transform.clip_box;
        inspector.insert_child_after(&row, inspector.first_child().as_ref());
        Self {
            pad,
            zoom,
            roll,
            reset,
            stage: Rc::new(Cell::new(Stage::Layout)),
            stages,
            syncing: parts.shared.inspector_syncing.clone(),
        }
    }

    pub(super) fn sync(&self, clip: Option<&MotionSegment>, perspective: f64) {
        let pose = clip
            .map(|clip| self.stage.get().pose(clip))
            .unwrap_or_default();
        self.pad.set_transform(StaticImageTransform {
            yaw: pose.rotation_y,
            pitch: pose.rotation_x,
            roll: pose.rotation_z,
            zoom: pose.scale,
            pos_x: pose.pos_x,
            pos_y: pose.pos_y,
            perspective,
        });
        self.zoom.set_value(pose.scale);
        self.roll.set_value(pose.rotation_z);
        for (stage, _, icon) in &self.stages {
            icon.set_label(match stage {
                Stage::Enter if clip.is_some_and(|c| c.entry_pose.is_some()) => "→",
                Stage::Exit if clip.is_some_and(|c| c.exit_pose.is_some()) => "↗",
                Stage::Layout if clip.is_some_and(|c| c.exit_pose.is_some()) => "3",
                Stage::Layout => "2",
                _ => "⊘",
            });
        }
    }

    pub(super) fn install(
        &self,
        session: &MotionSession,
        redraw: Redraw,
        live: RequestLivePreview,
        replay: RequestTransitionPreview,
    ) {
        for (stage, button, _) in &self.stages {
            let stage = *stage;
            let current = self.stage.clone();
            let runtime = session.runtime.clone();
            let redraw = redraw.clone();
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                current.set(stage);
                let mut runtime = runtime.borrow_mut();
                runtime.stop_auto_preview();
                if let Some(clip) = runtime.motion.selected_segment() {
                    runtime.motion.playhead = stage.time(clip);
                }
                drop(runtime);
                redraw();
            });
        }
        let edit = {
            let runtime = session.runtime.clone();
            let stage = self.stage.clone();
            let syncing = self.syncing.clone();
            let replay = replay.clone();
            Rc::new(move |pose: Option<StaticImageTransform>, animate: bool| {
                if syncing.get() {
                    return;
                }
                let mut runtime = runtime.borrow_mut();
                let time = runtime.motion.playhead;
                runtime.begin_motion_edit();
                if runtime.motion.selected_segment().is_none() {
                    runtime.motion.selected = runtime.motion.segment_index_at(time);
                    if runtime.motion.selected.is_none() {
                        runtime.motion.add_segment_at(time);
                    }
                    runtime.motion.selected_text = None;
                }
                let Some(clip) = runtime.motion.selected_segment() else {
                    return;
                };
                let start = clip.start;
                let (mut enter, mut target, mut exit) = (clip.entry_pose, clip.to, clip.exit_pose);
                let value = pose.map(StaticImageTransform::motion_transform);
                match stage.get() {
                    Stage::Enter => enter = value,
                    Stage::Layout => target = value.unwrap_or_default(),
                    Stage::Exit => exit = value,
                }
                runtime.motion.set_camera_poses(enter, target, exit);
                if let Some(clip) = runtime.motion.selected_segment() {
                    runtime.motion.playhead = stage.get().time(clip);
                }
                drop(runtime);
                redraw();
                if animate {
                    replay(start);
                } else {
                    live();
                }
            })
        };
        let dragging = Rc::new(Cell::new(false));
        self.pad.connect_interaction(
            {
                let dragging = dragging.clone();
                move || dragging.set(true)
            },
            {
                let dragging = dragging.clone();
                let runtime = session.runtime.clone();
                move || {
                    dragging.set(false);
                    let start = runtime.borrow().motion.selected_segment().map(|s| s.start);
                    if let Some(start) = start {
                        replay(start);
                    }
                }
            },
        );
        self.pad.connect_changed({
            let edit = edit.clone();
            move |pose| edit(Some(pose), !dragging.get())
        });
        self.reset.connect_clicked({
            let edit = edit.clone();
            move |_| edit(None, true)
        });
        for (slider, is_zoom) in [(&self.zoom, true), (&self.roll, false)] {
            let pad = self.pad.clone();
            let edit = edit.clone();
            slider.connect_value_changed(move |slider| {
                let mut pose = pad.pose();
                if is_zoom {
                    pose.zoom = slider.value();
                } else {
                    pose.roll = slider.value();
                }
                edit(Some(pose), true);
            });
        }
    }
}
