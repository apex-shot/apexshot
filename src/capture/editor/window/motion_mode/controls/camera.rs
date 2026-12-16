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
use gtk4::{
    prelude::*, Box as GtkBox, Button, DrawingArea, Image, Label, Orientation, ToggleButton,
};
use std::cell::Cell;
use std::rc::Rc;

mod gallery;

/// How many clip dots the stage navigator shows at once. The window follows
/// the active clip so a long track still has a stable nav row.
const NAV_DOT_WINDOW: usize = 7;

/// The state the nav row last painted: clip count, active clip, and the
/// half-open window of clip indices the dots represent.
type NavState = (usize, Option<usize>, usize, usize);

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Enter,
    Layout,
    Exit,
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
    stages: Vec<(Stage, ToggleButton, gtk4::Widget)>,
    enter_effect: Rc<Cell<MotionEdgeAnimation>>,
    exit_effect: Rc<Cell<MotionEdgeAnimation>>,
    syncing: Rc<Cell<bool>>,
    layout_page: GtkBox,
    clip_box: GtkBox,
    edge_duration: FillSlider,
    pose_row: GtkBox,
    start_pose: ToggleButton,
    middle_pose: ToggleButton,
    end_pose: ToggleButton,
    gallery: gallery::EdgeGallery,
    gallery_widget: GtkBox,
    last_selection: Rc<Cell<Option<usize>>>,
    nav: GtkBox,
    prev: Button,
    next: Button,
    nav_dots: Vec<Label>,
    nav_leading: Label,
    nav_trailing: Label,
    nav_state: Rc<Cell<Option<NavState>>>,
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
        // The pose editor and gallery occupy the same left-panel slot. Only
        // one of them is visible for the stage the inspector is showing.
        let layout_page = GtkBox::new(Orientation::Vertical, 8);
        let pose_row = GtkBox::new(Orientation::Horizontal, 0);
        pose_row.add_css_class("editor-transform-tabs");
        pose_row.set_homogeneous(true);
        let start_pose = ToggleButton::with_label(&t("Start"));
        let middle_pose = ToggleButton::with_label(&t("Layout"));
        let end_pose = ToggleButton::with_label(&t("End"));
        middle_pose.set_group(Some(&start_pose));
        end_pose.set_group(Some(&start_pose));
        end_pose.set_active(true);
        pose_row.append(&start_pose);
        pose_row.append(&middle_pose);
        pose_row.append(&end_pose);
        layout_page.append(&pose_row);
        layout_page.append(&header);
        layout_page.append(&pad.widget());
        layout_page.append(&zoom.widget());
        layout_page.append(&roll.widget());
        layout_page.append(&perspective.widget());
        layout_page.append(&layouts);
        root.append(&layout_page);

        let gallery = gallery::EdgeGallery::new(session);
        let gallery_widget = gallery.widget();
        gallery_widget.set_visible(false);
        root.append(&gallery_widget);

        let prev = nav_button("go-previous-symbolic", &t("Previous camera clip"));
        let next = nav_button("go-next-symbolic", &t("Next camera clip"));
        let nav_dots_box = GtkBox::new(Orientation::Horizontal, 3);
        nav_dots_box.set_halign(gtk4::Align::Center);
        nav_dots_box.set_valign(gtk4::Align::Center);
        nav_dots_box.set_hexpand(true);
        let nav_leading = nav_ellipsis();
        nav_dots_box.append(&nav_leading);
        let mut nav_dots = Vec::new();
        for _ in 0..NAV_DOT_WINDOW {
            let dot = Label::new(Some("\u{2022}"));
            dot.set_opacity(0.45);
            dot.set_visible(false);
            nav_dots_box.append(&dot);
            nav_dots.push(dot);
        }
        let nav_trailing = nav_ellipsis();
        nav_dots_box.append(&nav_trailing);
        let nav = GtkBox::new(Orientation::Horizontal, 2);
        nav.set_hexpand(true);
        nav.append(&prev);
        nav.append(&nav_dots_box);
        nav.append(&next);

        let row = GtkBox::new(Orientation::Horizontal, 0);
        row.set_homogeneous(true);
        row.add_css_class("editor-border-corner-row");
        let enter_effect = Rc::new(Cell::new(MotionEdgeAnimation::None));
        let exit_effect = Rc::new(Cell::new(MotionEdgeAnimation::None));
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
            let icon: gtk4::Widget = match stage {
                Stage::Layout => Label::new(Some("0")).upcast(),
                Stage::Enter => effect_icon(enter_effect.clone()).upcast(),
                Stage::Exit => effect_icon(exit_effect.clone()).upcast(),
            };
            if stage != Stage::Layout {
                let effect = if stage == Stage::Enter {
                    enter_effect.get()
                } else {
                    exit_effect.get()
                };
                button.set_tooltip_text(Some(&t(gallery::effect_label(effect))));
            }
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
        // The stage row stays visible with no clips selected, so it lives
        // beside the clip card instead of inside it.
        let stage_header = GtkBox::new(Orientation::Vertical, 6);
        stage_header.append(&nav);
        stage_header.append(&row);
        parts
            .panels
            .inspector
            .insert_child_after(&stage_header, Some(&parts.shared.clip_hint));

        let edge_duration =
            FillSlider::new_with_value_text(&t("Duration"), |v, _, _| format!("{v:.0}ms"));
        edge_duration.set_range(100.0, 4000.0);
        edge_duration.set_increments(10.0, 100.0);
        stage_header.append(&edge_duration.widget());

        let initial_selection = session.runtime.borrow().motion.selected;
        Self {
            pad,
            zoom,
            roll,
            reset,
            stage: Rc::new(Cell::new(Stage::Layout)),
            stages,
            enter_effect,
            exit_effect,
            syncing: parts.shared.inspector_syncing.clone(),
            layout_page,
            clip_box: parts.transform.clip_box.clone(),
            edge_duration,
            pose_row,
            start_pose,
            middle_pose,
            end_pose,
            gallery,
            gallery_widget,
            last_selection: Rc::new(Cell::new(initial_selection)),
            nav,
            prev,
            next,
            nav_dots,
            nav_leading,
            nav_trailing,
            nav_state: Rc::new(Cell::new(None)),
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
        for (button_stage, button, icon) in &self.stages {
            match button_stage {
                Stage::Layout => {
                    if let Some(label) = icon.downcast_ref::<Label>() {
                        label.set_label(&segment_count.to_string());
                    }
                }
                _ => {
                    let (effect, current) = match button_stage {
                        Stage::Enter => (enter_animation, &self.enter_effect),
                        _ => (exit_animation, &self.exit_effect),
                    };
                    if current.get() != effect {
                        current.set(effect);
                        icon.queue_draw();
                        button.set_tooltip_text(Some(&t(gallery::effect_label(effect))));
                    }
                }
            }
            if *button_stage == stage && !button.is_active() {
                let was_syncing = self.syncing.replace(true);
                button.set_active(true);
                self.syncing.set(was_syncing);
            }
        }

        let showing_gallery = stage != Stage::Layout;
        self.layout_page.set_visible(!showing_gallery);
        self.gallery_widget.set_visible(showing_gallery);
        self.edge_duration.widget().set_visible(showing_gallery);
        // The clip card holds the timing controls, which belong to Layouts.
        self.clip_box
            .set_visible(clip.is_some() && !showing_gallery);
        if showing_gallery {
            let active = match stage {
                Stage::Exit => exit_animation,
                _ => enter_animation,
            };
            let seconds = if stage == Stage::Exit {
                exit_seconds
            } else {
                enter_seconds
            };
            self.edge_duration.set_value(seconds * 1000.0);
            self.edge_duration
                .set_sensitive(active != MotionEdgeAnimation::None);
            self.gallery.sync(stage == Stage::Exit, active);
        }
        self.sync_nav(selected_index, segment_count);
    }

    pub(super) fn showing_layouts(&self) -> bool {
        self.stage.get() == Stage::Layout
    }

    pub(super) fn install(
        &self,
        session: &MotionSession,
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
        for (stage, button, _) in &self.stages {
            let stage = *stage;
            let current = self.stage.clone();
            let runtime = session.runtime.clone();
            let redraw = redraw.clone();
            let last_selection = self.last_selection.clone();
            let syncing = self.syncing.clone();
            button.connect_clicked(move |_| {
                if syncing.get() {
                    return;
                }
                current.set(stage);
                {
                    let mut runtime = runtime.borrow_mut();
                    stop_preview(&mut runtime);
                    runtime.source_selected = false;
                    match stage {
                        Stage::Layout => {
                            let count = runtime.motion.segments.len();
                            let remembered = last_selection.get().filter(|index| *index < count);
                            runtime.motion.selected =
                                remembered.or_else(|| (count > 0).then_some(0));
                            runtime.motion.selected_text = None;
                            if let Some(index) = runtime.motion.selected {
                                if let Some(clip) = runtime.motion.segments.get(index) {
                                    let time = layout_time(clip);
                                    runtime.motion.playhead = time;
                                }
                            }
                        }
                        Stage::Enter | Stage::Exit => {
                            if let Some(selected) = runtime
                                .motion
                                .selected
                                .filter(|index| *index < runtime.motion.segments.len())
                            {
                                last_selection.set(Some(selected));
                            }
                            runtime.motion.selected = None;
                            runtime.motion.selected_text = None;
                            preview_edge(&mut runtime, stage == Stage::Exit);
                        }
                    }
                }
                redraw();
            });
        }
        self.prev.connect_clicked({
            let runtime = session.runtime.clone();
            let current = self.stage.clone();
            let syncing = self.syncing.clone();
            let last_selection = self.last_selection.clone();
            let redraw = redraw.clone();
            move |_| {
                if syncing.get() {
                    return;
                }
                let mut runtime = runtime.borrow_mut();
                let count = runtime.motion.segments.len();
                let active = runtime
                    .motion
                    .selected
                    .or(last_selection.get())
                    .filter(|index| *index < count);
                let Some(target) = active.and_then(|index| index.checked_sub(1)) else {
                    return;
                };
                select_clip(&mut runtime, target);
                current.set(Stage::Layout);
                last_selection.set(Some(target));
                drop(runtime);
                redraw();
            }
        });
        self.next.connect_clicked({
            let runtime = session.runtime.clone();
            let current = self.stage.clone();
            let syncing = self.syncing.clone();
            let last_selection = self.last_selection.clone();
            let redraw = redraw.clone();
            move |_| {
                if syncing.get() {
                    return;
                }
                let mut runtime = runtime.borrow_mut();
                let count = runtime.motion.segments.len();
                let active = runtime
                    .motion
                    .selected
                    .or(last_selection.get())
                    .filter(|index| *index < count);
                let target = match active {
                    Some(index) if index + 1 < count => Some(index + 1),
                    Some(_) => None,
                    None if count > 0 => Some(0),
                    None => None,
                };
                let Some(target) = target else {
                    return;
                };
                select_clip(&mut runtime, target);
                current.set(Stage::Layout);
                last_selection.set(Some(target));
                drop(runtime);
                redraw();
            }
        });
        let edit = {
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
                redraw();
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
                move || {
                    dragging.set(false);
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

    fn sync_nav(&self, selected_index: Option<usize>, segment_count: usize) {
        let active = selected_index
            .or_else(|| self.last_selection.get())
            .filter(|index| *index < segment_count);
        let window = NAV_DOT_WINDOW.min(segment_count);
        let start = if segment_count <= NAV_DOT_WINDOW {
            0
        } else {
            let center = active.unwrap_or(0);
            center
                .saturating_sub(NAV_DOT_WINDOW / 2)
                .min(segment_count - NAV_DOT_WINDOW)
        };
        let end = (start + window).min(segment_count);
        let key = (segment_count, active, start, end);
        if self.nav_state.get() == Some(key) {
            return;
        }
        self.nav_state.set(Some(key));
        self.nav.set_visible(segment_count > 1);
        self.nav_leading.set_visible(start > 0);
        self.nav_trailing.set_visible(end < segment_count);
        for (offset, dot) in self.nav_dots.iter().enumerate() {
            let visible = offset < window;
            dot.set_visible(visible);
            if visible {
                dot.set_opacity(if active == Some(start + offset) {
                    1.0
                } else {
                    0.45
                });
            }
        }
        self.prev
            .set_sensitive(active.is_some_and(|index| index > 0));
        self.next.set_sensitive(match active {
            Some(index) => index + 1 < segment_count,
            None => segment_count > 0,
        });
    }
}

fn pose_time(clip: &MotionSegment, start: bool, end: bool) -> f64 {
    if start {
        clip.start
    } else if end {
        clip.start + clip.duration().min(clip.timing.transition_duration)
    } else {
        layout_time(clip)
    }
}

/// Whether the playhead at `time` is resting on the clip's end pose. Start
/// and legacy Layout edits keep a still preview at their own pose instead of
/// replaying the transition to its end.
fn pose_reaches_transition_end(clip: &MotionSegment, time: f64) -> bool {
    let end = clip.start + clip.duration().min(clip.timing.transition_duration);
    (time - end).abs() <= 1e-6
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

fn nav_button(icon: &str, tooltip: &str) -> Button {
    let button = Button::new();
    let image = Image::from_icon_name(icon);
    image.set_pixel_size(12);
    button.set_child(Some(&image));
    button.add_css_class("editor-transform-reset-icon");
    button.set_tooltip_text(Some(tooltip));
    button
}

fn nav_ellipsis() -> Label {
    let label = Label::new(Some("\u{2026}"));
    label.set_opacity(0.45);
    label.set_visible(false);
    label
}

/// The stage row's leading glyph for an edge stage: the selected effect,
/// drawn exactly as the gallery draws it, including the crossed circle for
/// `None`.
fn effect_icon(effect: Rc<Cell<MotionEdgeAnimation>>) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(18);
    area.set_content_height(18);
    area.set_halign(gtk4::Align::Center);
    area.set_valign(gtk4::Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |area, cr, width, height| {
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));
        gallery::paint_glyph_centered(cr, effect.get(), w / 2.0, h / 2.0, 18.0, area.color());
    });
    area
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
        assert!(!pose_reaches_transition_end(clip, start));
        assert!(!pose_reaches_transition_end(clip, layout));
        assert!(pose_reaches_transition_end(clip, end));
    }
}
