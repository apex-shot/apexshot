use super::super::super::static_transform_panel::transform_mode_tab;
use super::super::super::static_transform_preview::{
    transform_layouts_section, transform_reset_icon, CardTexture, TransformMode, TransformPreview,
};
use super::{
    MotionModeParts, MotionRuntime, MotionSession, Redraw, RequestLivePreview,
    RequestTransitionPreview,
};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::i18n::t;
use crate::recording::editor::model::{
    MotionEdgeAnimation, MotionSegment, MAX_MOTION_ZOOM, MIN_MOTION_ZOOM,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;
use gtk4::{prelude::*, Box as GtkBox, Button, Orientation, ToggleButton};
use std::cell::Cell;
use std::rc::Rc;

mod gallery;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stage {
    Enter,
    Layout,
    Exit,
}

pub(super) fn edge_label(effect: MotionEdgeAnimation) -> String {
    t(gallery::effect_label(effect))
}

pub(super) fn paint_effect_glyph(
    cr: &gtk4::cairo::Context,
    effect: MotionEdgeAnimation,
    width: f64,
    height: f64,
    color: gtk4::gdk::RGBA,
) {
    gallery::paint_effect_glyph(cr, effect, width, height, color);
}

fn layout_time(clip: &MotionSegment) -> f64 {
    let transition = clip.duration().min(clip.timing.transition_duration);
    // Legacy clips with an explicit exit visit the target halfway through.
    clip.start
        + if clip.exit_pose.is_some() {
            transition * 0.5
        } else {
            transition
        }
}

#[derive(Clone)]
pub(super) struct Camera {
    pad: TransformPreview,
    zoom: FillSlider,
    roll: FillSlider,
    reset: Button,
    stage: Rc<Cell<Stage>>,
    syncing: Rc<Cell<bool>>,
    layout_page: GtkBox,
    clip_box: GtkBox,
    edge_duration: FillSlider,
    pose_row: GtkBox,
    start_pose: ToggleButton,
    middle_pose: ToggleButton,
    end_pose: ToggleButton,
    gallery: gallery::EdgeGallery,
    gallery_page: GtkBox,
    last_selection: Rc<Cell<Option<usize>>>,
}

impl Camera {
    pub(super) fn new(parts: &MotionModeParts, session: &MotionSession) -> Self {
        // The source-state borrow is scoped so the gallery constructor and
        // the runtime read below cannot meet a held editor-state borrow.
        let (pad, layouts) = {
            let source = session.source_state.borrow();
            let state = source
                .as_ref()
                .expect("motion host installed with image state");
            let texture = CardTexture::new(session, true);
            let pad = TransformPreview::new(state, texture.clone());
            let layouts = transform_layouts_section(state, &texture, {
                let pad = pad.clone();
                Rc::new(move |pose| pad.emit(pose))
            });
            (pad, layouts)
        };
        let root = &parts.transform.camera_panel;
        root.add_css_class("editor-inspector-placeholder-shell");
        root.add_css_class("editor-appearance-pages");
        root.add_css_class("editor-transform-panel-shell");
        let zoom =
            FillSlider::new_with_value_text(&t("Zoom"), |v, _, _| format!("{:.0}%", v * 100.0));
        zoom.set_range(MIN_MOTION_ZOOM, MAX_MOTION_ZOOM);
        zoom.set_increments(0.01, 0.1);
        zoom.set_value(1.0);
        let (_, _, roll) = super::super::widgets::angle_slider_row(&t("Rotation"), 0.0);
        let perspective = parts.transform.perspective_slider.clone();
        let zoom_tab = transform_mode_tab(TransformMode::Zoom);
        let tilt_tab = transform_mode_tab(TransformMode::Tilt);
        tilt_tab.set_group(Some(&zoom_tab));
        let modes = GtkBox::new(Orientation::Horizontal, 0);
        modes.add_css_class("editor-transform-tabs");
        modes.set_homogeneous(true);
        modes.set_hexpand(true);
        modes.append(&zoom_tab);
        modes.append(&tilt_tab);
        zoom_tab.set_active(true);
        roll.widget().set_visible(false);
        perspective.set_sensitive(false);
        pad.set_mode(TransformMode::Zoom);
        tilt_tab.connect_toggled({
            let pad = pad.clone();
            let zoom = zoom.widget();
            let roll = roll.widget();
            let perspective = perspective.clone();
            move |tab| {
                let tilt = tab.is_active();
                pad.set_mode(if tilt {
                    TransformMode::Tilt
                } else {
                    TransformMode::Zoom
                });
                zoom.set_visible(!tilt);
                roll.set_visible(tilt);
                perspective.set_sensitive(tilt);
            }
        });
        let reset = Button::new();
        reset.set_child(Some(&transform_reset_icon()));
        reset.set_tooltip_text(Some(&t("Reset this pose")));
        reset.add_css_class("editor-transform-reset-icon");
        reset.set_valign(gtk4::Align::Center);
        let header = GtkBox::new(Orientation::Horizontal, 8);
        header.append(&modes);
        header.append(&reset);
        // The pose editor and gallery occupy the same sidebar slot. Only
        // one of them is visible for the stage the inspector is showing.
        let layout_page = GtkBox::new(Orientation::Vertical, 8);
        let pose_row = GtkBox::new(Orientation::Horizontal, 0);
        pose_row.add_css_class("editor-border-corner-row");
        pose_row.set_homogeneous(true);
        let start_pose = ToggleButton::with_label(&t("Start"));
        let middle_pose = ToggleButton::with_label(&t("Layout"));
        let end_pose = ToggleButton::with_label(&t("End"));
        middle_pose.set_group(Some(&start_pose));
        end_pose.set_group(Some(&start_pose));
        end_pose.set_active(true);
        for button in [&start_pose, &middle_pose, &end_pose] {
            button.add_css_class("editor-border-corner-option");
            button.set_has_frame(false);
            pose_row.append(button);
        }
        layout_page.append(&header);
        layout_page.append(&pad.widget());
        layout_page.append(&zoom.widget());
        layout_page.append(&roll.widget());
        layout_page.append(&perspective.widget());
        layout_page.append(&layouts);

        let gallery = gallery::EdgeGallery::new(session);
        let gallery_widget = gallery.widget();

        // The pose row lives with the clip detail page in the left sidebar;
        // the right sidebar owns the pose editor and the edge galleries.
        parts.transform.hierarchy.prepend_detail(&pose_row);
        root.append(&layout_page);

        let edge_duration =
            FillSlider::new_with_value_text(&t("Duration"), |v, _, _| format!("{v:.0}ms"));
        edge_duration.set_range(100.0, 4000.0);
        edge_duration.set_increments(10.0, 100.0);
        let gallery_page = GtkBox::new(Orientation::Vertical, 8);
        gallery_page.set_visible(false);
        let animation_heading = gtk4::Label::new(Some(&t("Animation")));
        animation_heading.add_css_class("editor-inspector-title");
        animation_heading.set_xalign(0.0);
        gallery_page.append(&animation_heading);
        gallery_page.append(&edge_duration.widget());
        gallery_page.append(&gallery_widget);
        root.append(&gallery_page);

        let initial_selection = session.runtime.borrow().motion.selected;
        Self {
            pad,
            zoom,
            roll,
            reset,
            stage: Rc::new(Cell::new(Stage::Layout)),
            syncing: parts.shared.inspector_syncing.clone(),
            layout_page,
            clip_box: parts.transform.clip_box.clone(),
            edge_duration,
            pose_row,
            start_pose,
            middle_pose,
            end_pose,
            gallery,
            gallery_page,
            last_selection: Rc::new(Cell::new(initial_selection)),
        }
    }

    pub(super) fn sync(
        &self,
        clip: Option<&MotionSegment>,
        selected_index: Option<usize>,
        segment_count: usize,
        perspective: f64,
        (enter_animation, enter_seconds): (MotionEdgeAnimation, f64),
        (exit_animation, exit_seconds): (MotionEdgeAnimation, f64),
    ) {
        let mut stage = self.stage.get();
        // A clip picked in the timeline always takes the inspector back to
        // Layouts, where its pose controls live.
        if stage != Stage::Layout && selected_index.is_some_and(|index| index < segment_count) {
            stage = Stage::Layout;
            self.stage.set(stage);
        }
        if let Some(index) = selected_index.filter(|index| *index < segment_count) {
            self.last_selection.set(Some(index));
        }
        let opening =
            clip.is_some_and(|clip| clip.start == 0.0 && clip.timing.transition_duration > 0.0);
        self.pose_row.set_visible(opening);
        let has_middle = opening && clip.is_some_and(|clip| clip.exit_pose.is_some());
        self.middle_pose.set_visible(has_middle);
        if !opening || (!has_middle && self.middle_pose.is_active()) {
            self.end_pose.set_active(true);
        }
        let pose = clip
            .map(|clip| {
                if self.start_pose.is_active() {
                    clip.incoming_pose()
                } else if opening && self.end_pose.is_active() {
                    clip.exit_pose.unwrap_or(clip.to)
                } else {
                    clip.to
                }
            })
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
        let showing_gallery = stage != Stage::Layout;
        self.layout_page.set_visible(!showing_gallery);
        self.gallery_page.set_visible(showing_gallery);
        // The clip card holds the timing controls, which belong to Layouts.
        self.clip_box
            .set_visible(clip.is_some() && !showing_gallery && !self.start_pose.is_active());
        let (effect, seconds) = if stage == Stage::Exit {
            (exit_animation, exit_seconds)
        } else {
            (enter_animation, enter_seconds)
        };
        self.edge_duration.widget().set_visible(showing_gallery);
        self.edge_duration
            .set_sensitive(showing_gallery && effect != MotionEdgeAnimation::None);
        if showing_gallery {
            self.edge_duration.set_value(seconds * 1000.0);
            self.gallery.sync(stage == Stage::Exit, effect);
        }
    }

    /// Switch between the clip pose editor and the Enter/Exit galleries.
    pub(super) fn switch_stage(
        &self,
        stage: Stage,
        runtime: &Rc<std::cell::RefCell<MotionRuntime>>,
        redraw: &Redraw,
    ) {
        if self.syncing.get() {
            return;
        }
        self.stage.set(stage);
        {
            let mut runtime = runtime.borrow_mut();
            stop_preview(&mut runtime);
            runtime.source_selected = false;
            match stage {
                Stage::Layout => {
                    let count = runtime.motion.segments.len();
                    let remembered = self.last_selection.get().filter(|index| *index < count);
                    runtime.motion.selected = remembered.or_else(|| (count > 0).then_some(0));
                    runtime.motion.selected_text = None;
                    if let Some(index) = runtime.motion.selected {
                        if let Some(clip) = runtime.motion.segments.get(index) {
                            runtime.motion.playhead = layout_time(clip);
                        }
                    }
                }
                Stage::Enter | Stage::Exit => {
                    if let Some(selected) = runtime
                        .motion
                        .selected
                        .filter(|index| *index < runtime.motion.segments.len())
                    {
                        self.last_selection.set(Some(selected));
                    }
                    runtime.motion.selected = None;
                    runtime.motion.selected_text = None;
                    preview_edge(&mut runtime, stage == Stage::Exit);
                }
            }
        }
        redraw();
    }

    pub(super) fn install(
        &self,
        session: &MotionSession,
        track: &gtk4::DrawingArea,
        redraw: Redraw,
        live: RequestLivePreview,
        replay: RequestTransitionPreview,
    ) {
        for button in [&self.start_pose, &self.middle_pose, &self.end_pose] {
            let runtime = session.runtime.clone();
            let redraw = redraw.clone();
            let syncing = self.syncing.clone();
            let start = button == &self.start_pose;
            let end = button == &self.end_pose;
            button.connect_clicked(move |button| {
                if syncing.get() {
                    return;
                }
                button.set_active(true);
                let mut runtime = runtime.borrow_mut();
                let Some(clip) = runtime.motion.selected_segment() else {
                    return;
                };
                let time = pose_time(clip, start, end);
                stop_preview(&mut runtime);
                runtime.hover_time = None;
                runtime.hover_track = None;
                runtime.motion.playhead = time;
                drop(runtime);
                redraw();
            });
        }
        self.gallery.install(redraw.clone());
        self.edge_duration.connect_value_changed({
            let runtime = session.runtime.clone();
            let stage = self.stage.clone();
            let syncing = self.syncing.clone();
            let redraw = redraw.clone();
            move |slider| {
                if syncing.get() || stage.get() == Stage::Layout {
                    return;
                }
                let exit = stage.get() == Stage::Exit;
                let mut runtime = runtime.borrow_mut();
                let seconds = (slider.value() / 1000.0).min(runtime.motion.duration * 0.5);
                runtime.begin_motion_edit();
                if exit {
                    runtime.motion.exit_seconds = seconds;
                } else {
                    runtime.motion.enter_seconds = seconds;
                }
                preview_edge(&mut runtime, exit);
                drop(runtime);
                redraw();
            }
        });
        let edit = {
            let track = track.clone();
            let start_pose = self.start_pose.clone();
            let end_pose = self.end_pose.clone();
            let runtime = session.runtime.clone();
            let syncing = self.syncing.clone();
            let replay = replay.clone();
            let redraw = redraw.clone();
            let live = live.clone();
            let last_selection = self.last_selection.clone();
            Rc::new(move |pose: Option<StaticImageTransform>, animate: bool| {
                if syncing.get() {
                    return;
                }
                let mut runtime = runtime.borrow_mut();
                let time = runtime.motion.playhead;
                if runtime.motion.selected_segment().is_none()
                    && runtime.motion.segment_index_at(time).is_none()
                    && super::super::super::motion_timeline::available_motion_span(
                        &runtime.motion,
                        time,
                        track.allocated_width().max(1) as f64,
                    )
                    .is_none()
                {
                    drop(runtime);
                    redraw();
                    return;
                }
                let selecting = runtime.motion.selected_segment().is_none();
                runtime.begin_motion_edit();
                if selecting {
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
                let mut entry = clip.entry_pose;
                let mut target = clip.to;
                let mut exit = clip.exit_pose;
                let pose = pose.map(StaticImageTransform::motion_transform);
                let at_start = start == 0.0 && start_pose.is_active();
                let at_end = start == 0.0 && end_pose.is_active();
                if at_start {
                    entry = pose;
                } else if at_end && exit.is_some() && clip.timing.transition_duration > 0.0 {
                    exit = Some(pose.unwrap_or_default());
                } else {
                    target = pose.unwrap_or_default();
                }
                let entry_is_opening = if at_start {
                    pose.is_some()
                } else {
                    clip.entry_pose_is_opening
                };
                runtime
                    .motion
                    .set_camera_poses(entry, target, exit, entry_is_opening);
                last_selection.set(runtime.motion.selected);
                let mut replay_to_end = false;
                if let Some(clip) = runtime.motion.selected_segment() {
                    let time = pose_time(clip, at_start, at_end);
                    replay_to_end = pose_reaches_transition_end(clip, time);
                    runtime.motion.playhead = time;
                }
                drop(runtime);
                // The pad already displays the dragged pose. Refresh the
                // timeline now, and sync the remaining controls on release.
                if animate || selecting {
                    redraw();
                } else {
                    track.queue_draw();
                }
                if animate && replay_to_end {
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
                let start_pose = self.start_pose.clone();
                let end_pose = self.end_pose.clone();
                let live = live.clone();
                let redraw = redraw.clone();
                move || {
                    dragging.set(false);
                    redraw();
                    let (start, replay_to_end) = {
                        let runtime = runtime.borrow();
                        let Some(clip) = runtime.motion.selected_segment() else {
                            return;
                        };
                        let at_start = clip.start == 0.0 && start_pose.is_active();
                        let at_end = clip.start == 0.0 && end_pose.is_active();
                        let time = pose_time(clip, at_start, at_end);
                        (clip.start, pose_reaches_transition_end(clip, time))
                    };
                    if replay_to_end {
                        replay(start);
                    } else {
                        live();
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

fn pose_time(clip: &MotionSegment, start: bool, end: bool) -> f64 {
    if start {
        clip.start
    } else if end {
        clip.end
    } else {
        layout_time(clip)
    }
}

/// Whether the playhead at `time` is resting on the clip's end pose. Start
/// and legacy Layout edits keep a still preview at their own pose instead of
/// replaying the transition to its end.
fn pose_reaches_transition_end(clip: &MotionSegment, time: f64) -> bool {
    let end = clip.start + clip.duration().min(clip.timing.transition_duration);
    time >= end - 1e-6
}

fn preview_edge(runtime: &mut MotionRuntime, exit: bool) {
    stop_preview(runtime);
    runtime.hover_time = None;
    runtime.hover_track = None;
    let motion = &mut runtime.motion;
    let duration = motion.edge_seconds(exit);
    let (effect, start, end) = if exit {
        (
            motion.exit_animation,
            motion.duration - duration,
            motion.duration,
        )
    } else {
        (motion.enter_animation, 0.0, duration)
    };
    motion.playhead = start;
    if effect != MotionEdgeAnimation::None {
        runtime.playing = true;
        runtime.preview_end = Some(end);
        runtime.last_tick = Some(std::time::Instant::now());
    }
}

fn stop_preview(runtime: &mut MotionRuntime) {
    runtime.stop_auto_preview();
    runtime.playing = false;
    runtime.last_tick = None;
}

pub(super) fn select_clip(runtime: &mut MotionRuntime, index: usize) {
    let Some(clip) = runtime.motion.segments.get(index) else {
        return;
    };
    let time = layout_time(clip);
    stop_preview(runtime);
    runtime.source_selected = false;
    runtime.motion.selected = Some(index);
    runtime.motion.selected_text = None;
    runtime.motion.playhead = time;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::{MotionState, MotionTransform};

    #[test]
    fn start_and_layout_pose_edits_do_not_replay_past_the_active_pose() {
        let mut motion = MotionState::default();
        let index = motion.add_segment_at(0.0).expect("opening move");
        motion.set_selected_transition_ms(600);
        motion.segments[index].exit_pose = Some(MotionTransform {
            scale: 1.5,
            ..MotionTransform::default()
        });
        let clip = &motion.segments[index];
        let start = pose_time(clip, true, false);
        let layout = layout_time(clip);
        let end = pose_time(clip, false, true);
        assert_eq!(start, clip.start);
        assert_eq!(end, clip.end);
        assert!(!pose_reaches_transition_end(clip, start));
        assert!(!pose_reaches_transition_end(clip, layout));
        assert!(pose_reaches_transition_end(clip, end));
    }
}
