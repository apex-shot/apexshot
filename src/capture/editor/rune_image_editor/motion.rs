//! Motion inspector navigation. The camera and text galleries follow the
//! selected layer, not just the active tool in the left column.

use crate::i18n;
use rune::{col, el, row, Color, Cursor, El, Tx};

use super::icons::{self, Icon};
use super::modal::{ConfirmKind, Modal, ModalHost};
use super::theme::Theme;
use super::{transform, widgets, EditorState, RuneImageEditorState as State, StaticImageTransform};
use crate::capture::editor::state::Look;
use crate::capture::editor::window::font_previews::{effect_glyph, effect_label, EFFECTS};
use crate::config::{load_config, save_config, AppConfig};
use crate::i18n::t as tr;
use crate::recording::editor::model::MotionTextAnimation as Effect;
use crate::recording::editor::model::{
    MotionEdgeAnimation as Edge, MotionState, MAX_MOTION_DURATION_SECONDS,
    MIN_MOTION_DURATION_SECONDS,
};

#[path = "motion/drag.rs"]
pub(super) mod drag;
#[path = "motion/easing.rs"]
mod easing;
#[path = "motion/export.rs"]
pub(super) mod export;
#[path = "motion/history.rs"]
mod history;
#[path = "motion/preview.rs"]
mod preview;
pub(super) use preview::Sample;
#[path = "motion/style.rs"]
mod style;
#[path = "motion/text.rs"]
mod text;
#[path = "motion/timeline.rs"]
pub(super) mod timeline;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Motion,
    Text,
    Canvas,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[default]
    Layout,
    Enter,
    Exit,
}

#[derive(Default)]
pub(super) struct Inspector {
    tool: Option<Tool>,
    model: MotionState,
    stage: Stage,
    collapsed: bool,
    detail: bool,
    start_pose: bool,
    text: text::Controls,
    title: drag::Title,
    easing: easing::Controls,
    timeline: timeline::Timeline,
    clip_menu: Option<timeline::ClipMenu>,
    transition: Option<timeline::Transition>,
    style: style::Controls,
    hover: Option<preview::Hover>,
    text_cache: preview::TextCache,
    history: history::History,
}

impl Inspector {
    pub(super) fn model(&self) -> &MotionState {
        &self.model
    }

    /// Takes up the timeline saved for the image.
    pub(super) fn restore(&mut self, model: MotionState) {
        self.model = model;
        self.history.clear();
    }

    pub(super) fn active(&self) -> bool {
        self.tool.is_some()
    }

    pub(super) fn clip_menu_open(&self) -> bool {
        self.clip_menu.is_some()
    }

    /// Keeps the Screenshot lane's picture; true when it changed.
    pub(super) fn keep_film(&mut self, source: &std::sync::Arc<image::RgbaImage>) -> bool {
        self.active() && self.timeline.keep_film(source)
    }

    pub(super) fn titles(&self) -> Option<&MotionState> {
        (self.active() && !self.model.text_segments.is_empty()).then_some(&self.model)
    }

    pub(super) fn pose(&self) -> Option<StaticImageTransform> {
        if !self.active() {
            return None;
        }
        // A hidden clip no longer moves the camera, selected or not.
        let hidden = self
            .model
            .selected_segment()
            .is_some_and(|clip| clip.is_disabled);
        let pose = if self.timeline.live || hidden {
            self.model.sample(self.model.playhead)
        } else {
            let clip = self.model.selected_segment()?;
            if self.start_pose {
                clip.incoming_pose()
            } else {
                clip.to
            }
        };
        Some(StaticImageTransform {
            zoom: pose.scale,
            yaw: pose.rotation_y,
            pitch: pose.rotation_x,
            roll: pose.rotation_z,
            pos_x: pose.pos_x,
            pos_y: pose.pos_y,
            perspective: self.model.perspective_intensity,
        })
    }

    /// The titles as a still shows them: fully on screen, whichever moment
    /// the camera pose is taken from.
    pub(super) fn still_titles(&self) -> Option<MotionState> {
        let mut model = self.titles()?.clone();
        let shown = model.selected_text.unwrap_or(0);
        let line = model
            .text_segments
            .get(shown)
            .or_else(|| model.text_segments.first())?;
        model.playhead =
            (line.start + line.entrance_seconds().max(0.5)).min((line.start + line.end) * 0.5);
        for line in &mut model.text_segments {
            line.settle_animation();
        }
        Some(model)
    }

    /// What the canvas shows: the frame's titles while playing or scrubbing.
    pub(super) fn canvas_titles(&self) -> Option<MotionState> {
        if self.live() {
            self.titles().cloned()
        } else {
            self.still_titles()
        }
    }

    /// `still_titles` without the ease between two places.
    pub(super) fn settled_titles(&self) -> Option<MotionState> {
        let mut model = self.still_titles()?;
        for line in &mut model.text_segments {
            line.format.outside_from_anchor = None;
            line.format.outside_from_alignment = None;
            line.format.outside_card_start = None;
            line.format.outside_drag_offset = (0.0, 0.0);
            line.format.outside_mix = 1.0;
        }
        Some(model)
    }

    pub(super) fn hover_frame(&self, sample: Sample) -> Option<&rune::Pixels> {
        self.hover
            .as_ref()
            .filter(|hover| hover.sample == sample && sample != Sample::Timing)
            .map(|hover| &hover.frame)
    }

    // Preview the pose without writing a motion edit into the still's history.
    pub(super) fn preview_snapshot(
        &self,
        editor: &EditorState,
    ) -> impl FnOnce() -> EditorState + Send + 'static {
        let snapshot = editor.export_snapshot();
        let pose = self.pose();
        move || {
            let mut document = snapshot();
            if let Some(pose) = pose {
                document.static_image_transform = pose;
            }
            document
        }
    }

    pub(super) fn set_pose(&mut self, pose: StaticImageTransform) {
        self.stop_playback();
        let model = &mut self.model;
        if model.selected_segment().is_none() {
            model.selected = model
                .segment_index_at(model.playhead)
                .or_else(|| model.add_segment_at(model.playhead));
            model.selected_text = None;
        }
        let Some(clip) = model.selected_segment().cloned() else {
            return;
        };
        let pose = pose.sanitized();
        model.perspective_intensity = pose.perspective;
        let target = pose.motion_transform();
        if self.start_pose {
            model.set_camera_poses(Some(target), clip.to, clip.exit_pose, true);
        } else {
            model.set_camera_poses(
                clip.entry_pose,
                target,
                clip.exit_pose,
                clip.entry_pose_is_opening,
            );
        }
    }

    fn select_clip(&mut self, index: usize, detail: bool) {
        self.stop_playback();
        self.stage = Stage::Layout;
        self.detail = detail;
        self.start_pose = false;
        self.model.selected_text = None;
        self.model.selected = self.model.segments.get(index).map(|_| index);
        if let Some(clip) = self.model.selected_segment() {
            self.model.playhead = clip.start;
        }
    }
}

fn clip_name(number: usize) -> String {
    i18n::tfmt("Motion {number}", &[("number", &number.to_string())])
}

/// Remember a "Don't show this again" tick.
fn skip_from_now_on(set: fn(&mut AppConfig)) {
    let mut config = load_config();
    set(&mut config);
    if let Err(error) = save_config(&config) {
        eprintln!("Could not save the confirmation preference: {error}");
    }
}

impl State {
    /// The switch between Static and Motion, asking first when something
    /// would be left behind.
    pub(super) fn switch_mode(&mut self, tx: &mut Tx) {
        let config = load_config();
        let card = if self.motion.active() {
            (self.motion.model.has_segments() && !config.skip_motion_to_static_confirm).then(|| {
                Modal::confirm(
                    ConfirmKind::Destructive,
                    tr("Clear motion effects?"),
                    tr("Switching to Static removes all motion effects from this image."),
                    tr("Clear effects"),
                    Some(&tr("Don't show this again")),
                    |s: &mut State, skip, tx: &mut Tx| {
                        if skip {
                            skip_from_now_on(|c| c.skip_motion_to_static_confirm = true);
                        }
                        s.switch_now(tx);
                    },
                )
            })
        } else {
            let annotated = self
                .editor
                .as_ref()
                .is_some_and(|editor| !editor.actions.is_empty());
            (annotated && !config.skip_static_to_motion_confirm).then(|| {
                Modal::confirm(
                    ConfirmKind::Warning,
                    tr("Switch to Motion?"),
                    tr("Motion uses a snapshot. Switch back to Static to edit annotations."),
                    tr("Continue"),
                    Some(&tr("Don't show this again")),
                    |s: &mut State, skip, tx: &mut Tx| {
                        if skip {
                            skip_from_now_on(|c| c.skip_static_to_motion_confirm = true);
                        }
                        s.switch_now(tx);
                    },
                )
            })
        };
        match card {
            Some(card) => self.open_modal(card),
            None => self.switch_now(tx),
        }
    }

    fn switch_now(&mut self, tx: &mut Tx) {
        self.space_held = false;
        if self.text_edit_active() {
            self.commit_text_edit();
        }
        self.motion.stop_playback();
        // Either way round, Motion starts a history of its own.
        self.motion.history.clear();
        if self.motion.active() {
            // Leaving Motion discards its clips and titles.
            let model = &mut self.motion.model;
            model.segments.clear();
            model.text_segments.clear();
            model.selected = None;
            model.selected_text = None;
            model.playhead = 0.0;
            self.motion.detail = false;
            self.motion.tool = None;
            self.reset_inspectors(tx);
        } else {
            self.open_tool(Tool::Motion, tx);
        }
    }

    fn open_tool(&mut self, tool: Tool, tx: &mut Tx) {
        self.motion.tool = Some(tool);
        match tool {
            Tool::Motion => self.motion.select_clip(0, false),
            Tool::Text => {
                self.motion.select_text(0);
                self.motion.detail = false;
                self.motion.start_pose = false;
            }
            Tool::Canvas => (),
        }
        self.reset_inspectors(tx);
    }

    fn confirm_delete_motion(&mut self) {
        let Some(selected) = self.motion.model.selected else {
            return;
        };
        self.open_modal(Modal::confirm(
            ConfirmKind::Destructive,
            tr("Delete motion clip?"),
            tr("This removes the selected motion clip from the timeline."),
            tr("Delete"),
            None,
            move |s: &mut State, _, tx: &mut Tx| {
                if s.motion.model.selected != Some(selected) {
                    return;
                }
                s.motion.model.remove_selected();
                s.motion.select_clip(0, false);
                s.reset_inspectors(tx);
            },
        ));
    }

    fn confirm_clear_words(&mut self) {
        let selected = self.motion.model.selected_text;
        self.open_modal(Modal::confirm(
            ConfirmKind::Destructive,
            tr("Clear word styling?"),
            tr("This removes the custom styling from the selected words."),
            tr("Clear"),
            None,
            move |s: &mut State, _, _| {
                if s.motion.model.selected_text == selected {
                    s.motion.clear_words();
                    s.preview_dirty = true;
                }
            },
        ));
    }

    fn motion_step(&self) -> Option<history::Step> {
        Some(history::Step {
            model: self.motion.model.clone(),
            look: Look::of(self.editor.as_ref()?),
        })
    }

    /// Called after every event, so no control has to record its own edit.
    pub(super) fn record_motion_history(&mut self, now: f64) {
        // Playback only moves the playhead. A title preview starts with an
        // edit, which has to be recorded at once.
        if !self.motion.active() || (self.motion.playing() && !self.motion.previewing_title()) {
            return;
        }
        if let Some(step) = self.motion_step() {
            self.motion.history.observe(step, now);
        }
    }

    pub(super) fn undo_motion(&mut self) {
        let Some(current) = self.motion_step() else {
            return;
        };
        if let Some(step) = self.motion.history.undo(current) {
            self.apply_motion_step(step);
        }
    }

    pub(super) fn redo_motion(&mut self) {
        let Some(current) = self.motion_step() else {
            return;
        };
        if let Some(step) = self.motion.history.redo(current) {
            self.apply_motion_step(step);
        }
    }

    fn apply_motion_step(&mut self, step: history::Step) {
        self.motion.stop_playback();
        self.motion.hover = None;
        self.motion.clip_menu = None;
        self.motion.transition = None;
        self.close_menu();
        if let Some(editor) = &mut self.editor {
            step.look.restore(editor);
            self.watermark_text.text = editor.watermark.text.clone();
        }
        self.motion.model = step.model;
        self.request_preview();
    }

    fn reset_inspectors(&mut self, tx: &mut Tx) {
        self.motion.stop_playback();
        self.motion.hover = None;
        self.close_menu();
        self.preview_dirty = true;
        for key in ["left-sidebar-scroll", "right-sidebar-scroll"] {
            tx.scroll_to_instant(key, 0.0, 0.0);
        }
    }
}

pub(super) fn navigation(s: &State, t: &Theme) -> El {
    let mut tabs = widgets::navigation("motion-navigation", t);
    for (tool, key, name, icon) in [
        (Tool::Motion, "motion-tab", "Motion", Icon::Motion),
        (Tool::Text, "motion-text-tab", "Text", Icon::MotionText),
        (Tool::Canvas, "motion-canvas-tab", "Canvas", Icon::Canvas),
    ] {
        let active = s.motion.tool == Some(tool);
        tabs = tabs.child(
            widgets::navigation_tab(key, &i18n::t(name), active, t, |ink| {
                icons::icon(icon, 18., ink)
            })
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_tool(tool, tx)),
        );
    }
    tabs
}

pub(super) fn left_page(s: &State, t: &Theme) -> Option<El> {
    let motion = &s.motion;
    let page = match motion.tool? {
        Tool::Canvas => return None, // The same Appearance page as Static.
        Tool::Text if motion.model.selected_text_segment().is_none() => {
            return Some(text::empty(t))
        }
        Tool::Text => text::editor(motion, t),
        Tool::Motion if motion.detail && motion.model.selected_segment().is_some() => {
            detail(motion, t)
        }
        Tool::Motion => hierarchy(motion, t),
    };
    Some(widgets::sidebar_scroll(
        "left-sidebar-scroll",
        col().w_full().child(page),
    ))
}

pub(super) fn right_page(s: &State, t: &Theme) -> El {
    let motion = &s.motion;
    if motion.tool == Some(Tool::Text) && motion.model.selected_text_segment().is_some() {
        return text::gallery(motion, t);
    }
    if motion.active() && motion.stage != Stage::Layout {
        return edges(motion, &s.pixels, t);
    }
    transform::transform_panel(s, t)
}

fn action(key: &'static str, name: &str, t: &Theme) -> El {
    widgets::text_button(key, name, t, true)
        .h(32.0)
        .radius(8.0)
        .fill(Color::srgb(0x0a84ff))
        .hover(Color::srgb(0x0a76e6))
}

/// A choice with its own glyph, name and current value, ringed when picked.
fn card(key: impl Into<String>, name: &str, icon: El, value: &str, active: bool, t: &Theme) -> El {
    col()
        .key(key.into())
        .role("button")
        .label(name.to_owned())
        .checked(active)
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .h(66.0)
        .gap(3.0)
        .center()
        .radius(widgets::FIELD_RADIUS + 2.0)
        .fill(widgets::field_fill(t))
        .hover(t.press)
        .border(1.0, t.text.alpha(if active { 0.85 } else { 0.0 }))
        .cursor(Cursor::Pointer)
        .child(row().h(22.0).center().child(icon))
        .child(widgets::label(name, 11.0, 600.0, t.text))
        .child(widgets::label(value, 10.0, 400.0, t.text_muted))
}

/// The round-cornered row a clip sits in.
fn layer(key: &str, icon: El, name: &str, detail: &str, selected: bool, t: &Theme) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(name.to_owned())
        .focusable(true)
        .w_full()
        .h(widgets::FIELD_HEIGHT)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(widgets::FIELD_RADIUS)
        .fill(if selected {
            widgets::ink_color(t).alpha(0.11)
        } else {
            widgets::field_fill(t)
        })
        .hover(t.press)
        .cursor(Cursor::Pointer)
        .child(icon)
        .child(widgets::label(name, 12.0, 500.0, t.text))
        .child(el().grow(1.0))
        .child(widgets::label(detail, 11.0, 400.0, t.text_muted))
}

fn hierarchy(m: &Inspector, t: &Theme) -> El {
    let model = &m.model;
    let edge = |stage, key: &'static str, name: &'static str, effect| {
        let icon = if effect != Edge::None {
            icons::effect(effect_glyph(effect), t)
                .size(20.0, 20.0)
                .key(format!("{key}-icon-{effect:?}"))
        } else {
            icons::icon(
                if stage == Stage::Exit {
                    Icon::Exit
                } else {
                    Icon::Enter
                },
                18.0,
                t.text_muted,
            )
        };
        card(
            key,
            &i18n::t(name),
            icon,
            &i18n::t(effect_label(effect)),
            m.stage == stage,
            t,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.motion.stage = stage;
            s.motion.model.selected = None;
            s.motion.model.selected_text = None;
            s.reset_inspectors(tx);
            s.motion.preview_transition(stage == Stage::Exit);
            tx.request_poll();
        })
    };
    let transitions = widgets::panel_section("motion-transitions", t)
        .pb(12.0)
        .child(widgets::section_header(&i18n::t("Transitions"), t).h(36.0))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(edge(
                    Stage::Enter,
                    "motion-enter",
                    "Enter",
                    model.enter_animation,
                ))
                .child(edge(
                    Stage::Exit,
                    "motion-exit",
                    "Exit",
                    model.exit_animation,
                )),
        );

    let count = model.segments.len();
    let title = row()
        .key("motion-group")
        .role("button")
        .label(i18n::t("Motions"))
        .expanded(!m.collapsed)
        .focusable(true)
        .grow(1.0)
        .h_full()
        .gap(6.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .child(widgets::label(&i18n::t("Motions"), 12.0, 600.0, t.text))
        .child(widgets::label(
            &count.to_string(),
            11.0,
            500.0,
            t.text_muted,
        ))
        .child(icons::icon(
            if m.collapsed {
                Icon::ChevronDown
            } else {
                Icon::ChevronUp
            },
            12.0,
            t.text_muted,
        ))
        .on_press(|s: &mut State, _: &mut Tx| s.motion.collapsed = !s.motion.collapsed);
    let mut motions = widgets::panel_section("motion-clips", t)
        .pb(12.0)
        .gap(6.0)
        .child(row().w_full().h(36.0).items_center().child(title));
    if !m.collapsed {
        for (i, clip) in model.segments.iter().enumerate() {
            motions = motions.child(
                layer(
                    &format!("motion-clip-{i}"),
                    icons::icon(Icon::Tilt, 13.0, t.text_muted),
                    &clip_name(i + 1),
                    &format!("{:.1}s", clip.duration()),
                    model.selected == Some(i),
                    t,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.motion.select_clip(i, true);
                    s.reset_inspectors(tx);
                }),
            );
        }
    }
    let start = std::iter::once(model.playhead)
        .chain(std::iter::once(0.0))
        .chain(model.segments.iter().map(|c| c.end))
        .find(|&at| model.motion_add_span(at).is_some());
    motions = motions.child(
        action("motion-add", &i18n::t("+ Add Motion"), t)
            .w_full()
            .disabled(start.is_none())
            .opacity(if start.is_some() { 1.0 } else { 0.4 })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(i) = start.and_then(|at| s.motion.model.add_segment_at(at)) {
                    s.motion.collapsed = false;
                    s.motion.select_clip(i, false);
                    s.reset_inspectors(tx);
                }
            }),
    );

    let shutter = model.motion_blur_settings.shutter_angle;
    let composition = widgets::panel_section("motion-composition", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Composition"), t).h(32.0))
        .child(widgets::field_slider(
            "motion-duration",
            &i18n::t("Duration"),
            model.duration as f32,
            MIN_MOTION_DURATION_SECONDS as f32,
            MAX_MOTION_DURATION_SECONDS as f32,
            format!("{:.1}s", model.duration),
            t,
            |s, v| {
                s.motion.model.set_duration(v.into());
                s.preview_dirty = true;
            },
            true,
            false,
        ))
        .child(widgets::field_slider(
            "motion-blur",
            &i18n::t("Blur"),
            model.motion_blur as f32,
            0.0,
            1.0,
            format!("{:.0}%", model.motion_blur * 100.0),
            t,
            |s, v| s.motion.model.set_motion_blur(v.into()),
            true,
            false,
        ))
        .child(widgets::field_slider(
            "motion-shutter",
            &i18n::t("Shutter"),
            shutter as f32,
            0.0,
            360.0,
            format!("{shutter:.0}°"),
            t,
            |s, v| s.motion.model.motion_blur_settings.shutter_angle = v.into(),
            true,
            false,
        ));

    col()
        .key("motion-layers")
        .w_full()
        .child(transitions)
        .child(motions)
        .child(composition)
}

/// Tiles two to a row.
fn pairs(tiles: Vec<El>) -> El {
    let mut grid = col().w_full().gap(6.0);
    let odd = tiles.len() % 2 == 1;
    let mut tiles = tiles.into_iter();
    while let Some(first) = tiles.next() {
        let mut line = row().w_full().gap(6.0).child(first);
        match tiles.next() {
            Some(second) => line = line.child(second),
            None if odd => line = line.child(el().w(0.0).grow(1.0)),
            None => (),
        }
        grid = grid.child(line);
    }
    grid
}

fn detail(m: &Inspector, t: &Theme) -> El {
    let clip = m.model.selected_segment().unwrap();
    let number = m.model.selected.map_or(1, |index| index + 1);
    let back = widgets::plain_icon_button(
        "motion-back",
        Icon::ChevronLeft,
        &i18n::t("Back to motions"),
        t,
    )
    .size(22.0, 22.0)
    .on_press(|s: &mut State, tx: &mut Tx| {
        s.motion.detail = false;
        s.motion.start_pose = false;
        s.motion.model.selected = None;
        s.reset_inspectors(tx);
    });
    let delete = widgets::plain_icon_button(
        "motion-delete",
        Icon::Trash,
        &i18n::t("Delete motion clip"),
        t,
    )
    .size(22.0, 22.0)
    .on_press(|s: &mut State, _: &mut Tx| s.confirm_delete_motion());
    let header = row()
        .w_full()
        .h(32.0)
        .gap(6.0)
        .items_center()
        .child(back)
        .child(widgets::label(&clip_name(number), 12.0, 600.0, t.text))
        .child(el().grow(1.0))
        .child(delete);
    let mut top = widgets::panel_section("motion-clip-header", t)
        .pb(10.0)
        .gap(8.0)
        .child(header);
    let page = col().key("motion-detail").w_full();
    if clip.start == 0.0 && clip.timing.transition_duration > 0.0 {
        let mut poses = widgets::segment_tray("camera-pose", t);
        for (start, name) in [(true, "Start"), (false, "End")] {
            poses = poses.child(
                widgets::segment_button(
                    format!("camera-{name}"),
                    &i18n::t(name),
                    m.start_pose == start,
                    t,
                )
                .grow(1.0)
                .w_full()
                .on_press(move |s: &mut State, _: &mut Tx| {
                    s.motion.start_pose = start;
                    s.preview_dirty = true;
                }),
            );
        }
        top = top.child(widgets::property_row(&i18n::t("Camera"), poses, t));
        if m.start_pose {
            return page.child(top);
        }
    }
    page.child(top).child(easing::panel(m, clip, t))
}

fn effect_tile(
    key: String,
    name: &str,
    glyph: Effect,
    selected: bool,
    backdrop: &rune::Pixels,
    sample: preview::Sample,
    m: &Inspector,
    t: &Theme,
) -> El {
    let compact = glyph == Effect::None;
    let mut tile = col()
        .key(key)
        .role("button")
        .label(name.to_owned())
        .checked(selected)
        .focusable(true)
        .w_full()
        .h(if compact { 32.0 } else { 126.0 })
        .radius(if compact { 8.0 } else { 9.0 })
        .center()
        .gap(8.0)
        .fill(t.card)
        .hover(t.press)
        .cursor(Cursor::Pointer);
    if compact {
        let active_ink = if t.bg == Color::WHITE {
            Color::srgb(0xad470a)
        } else {
            Color::srgb(0xf0a07a)
        };
        return tile
            .fill(if selected {
                t.accent.alpha(0.18)
            } else {
                t.hover
            })
            .hover(if selected {
                t.accent.alpha(0.18)
            } else {
                t.press
            })
            .child(widgets::label(
                name,
                12.0,
                500.0,
                if selected {
                    active_ink
                } else {
                    t.text_secondary
                },
            ));
    }
    let preview = m.hover.as_ref().filter(|h| h.sample == sample);
    let light = t.bg == Color::WHITE;
    tile = tile
        .clip_rounded(9.0)
        .on_hover_change(move |s: &mut State, over, tx: &mut Tx| {
            s.hover_effect(sample, over, light, tx)
        });
    if let Some(hover) = preview {
        return tile.child(
            el().key("motion-hover-preview")
                .w_full()
                .h_full()
                .pixels_fit(&hover.frame, rune::SurfaceFit::Stretch)
                .inert(),
        );
    }
    tile = tile
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(backdrop, rune::SurfaceFit::Fit)
                .opacity(if selected { 0.35 } else { 0.14 })
                .inert(),
        )
        .child(icons::effect(glyph, t));
    if selected {
        tile = tile.border(1.5, t.accent).child(
            el().pin(None, Some(6.0), Some(6.0), None)
                .size(18.0, 18.0)
                .radius(9.0)
                .fill(t.accent)
                .center()
                .child(icons::icon(Icon::Check, 12.0, t.accent_text)),
        );
    }
    tile.child(widgets::label(
        name,
        12.0,
        500.0,
        if selected { t.accent } else { t.text },
    ))
}

fn edges(m: &Inspector, backdrop: &rune::Pixels, t: &Theme) -> El {
    let exit = m.stage == Stage::Exit;
    let effect = if exit {
        m.model.exit_animation
    } else {
        m.model.enter_animation
    };
    let ms = m.model.edge_seconds(exit) * 1000.0;
    let duration = widgets::panel_section("edge-timing", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Animation"), t).h(32.0))
        .child(widgets::field_slider(
            "edge-duration",
            &i18n::t("Duration"),
            ms as f32,
            100.0,
            4000.0,
            format!("{ms:.0}ms"),
            t,
            |s, v| {
                let m = &mut s.motion;
                if m.stage == Stage::Exit {
                    m.model.exit_seconds = v as f64 / 1000.0;
                } else {
                    m.model.enter_seconds = v as f64 / 1000.0;
                }
            },
            effect != Edge::None,
            false,
        ));
    let mut tiles = widgets::panel_section("edge-effects", t)
        .pb(12.0)
        .gap(8.0)
        .child(
            widgets::section_header(
                &if exit {
                    i18n::t("Exit Animations")
                } else {
                    i18n::t("Enter Animations")
                },
                t,
            )
            .h(32.0),
        );
    for value in EFFECTS {
        tiles = tiles.child(
            effect_tile(
                format!("edge-{value:?}"),
                &i18n::t(effect_label(value)),
                effect_glyph(value),
                effect == value,
                backdrop,
                preview::Sample::Edge(value, exit),
                m,
                t,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let model = &mut s.motion.model;
                if exit {
                    model.exit_animation = value;
                } else {
                    model.enter_animation = value;
                }
                s.motion.preview_transition(exit);
                s.preview_dirty = true;
                tx.request_poll();
            }),
        );
    }
    col()
        .key("edge-gallery")
        .w_full()
        .child(duration)
        .child(tiles)
}
