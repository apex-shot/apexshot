//! The Motion timeline: transport, ruler and the source, motion and text lanes.
//! It edits the same `MotionState` ranges as the GTK timeline.

use crate::i18n;
use rune::{col, el, row, Color, Cursor, El, LineCap, Phase, PointerPress, Shape, SurfaceFit, Tx};

use super::{icons, widgets, Icon, Inspector, Stage, State, Theme, Tool};
use crate::capture::editor::rune_image_editor::context_menu::{self, Item};
use crate::capture::editor::rune_image_editor::render::Frame;
use crate::capture::editor::rune_image_editor::transport::{
    self, button, clock, tone, wash, CLIP, FOOT, GUTTER, ROW, RULER,
};
use crate::capture::editor::window::font_previews::effect_label;
use crate::i18n::t as tr;
use crate::recording::editor::model::{
    MotionEdgeAnimation, MotionEffectTransformTiming, MotionTextAnimation, MotionTextSegment,
    MotionTransform,
};

/// How close to a clip's end a press trims it.
const EDGE: f64 = 9.0;
/// Snapping distance, in points.
const SNAP: f64 = 8.0;
/// Settled time shown around a title preview, and the hold on its last frame.
const PREVIEW_LEAD: f64 = 0.4;
const PREVIEW_REST: f64 = 0.35;

/// A stage of the selected title being shown after it was chosen.
#[derive(Clone, Copy)]
struct TitlePreview {
    stop: f64,
    /// Seconds still to hold the last frame.
    rest: f64,
    /// Where the playhead stood before.
    back: f64,
}

/// The stretch of the timeline that shows one stage of a title; None when that
/// stage does nothing.
fn title_span(line: &MotionTextSegment, phase: u8) -> Option<(f64, f64)> {
    if line.is_disabled {
        return None;
    }
    if phase == 1 {
        if line.phase_effect(1) == MotionTextAnimation::None {
            return None;
        }
        let (start, end) = line.emphasis_window();
        let end = if line.scales_over_clip() {
            end
        } else {
            end.min(start + 2.0 * line.phase_duration(1))
        };
        return (end > start).then_some((start, end));
    }
    let seconds = line.transition_seconds(phase);
    (seconds > 0.0).then(|| {
        if phase == 2 {
            (
                (line.end - seconds - PREVIEW_LEAD).max(line.start),
                line.end,
            )
        } else {
            (
                line.start,
                (line.start + seconds + PREVIEW_LEAD).min(line.end),
            )
        }
    })
}

/// The clip a right-click opened the menu on, and where.
#[derive(Clone, Copy)]
pub(in crate::capture::editor::rune_image_editor) struct ClipMenu {
    at: (f32, f32),
    lane: Lane,
    index: usize,
}
#[derive(Default)]
pub(in crate::capture::editor::rune_image_editor) struct Timeline {
    pub(super) playing: bool,
    /// The canvas shows the frame at the playhead, not the edited still.
    pub(super) live: bool,
    last_tick: Option<f64>,
    preview: Option<TitlePreview>,
    width: f32,
    hover: Option<(Lane, f64)>,
    /// Which end of the transition row is under the pointer; true for exit.
    edge_hover: Option<bool>,
    /// The time under the pointer.
    scrub: Option<f64>,
    drag: Option<Drag>,
    /// The Screenshot lane's picture, and the source it was taken from. It is
    /// the screenshot at rest, not what the canvas is playing.
    film: Option<(std::sync::Arc<image::RgbaImage>, rune::Pixels, f32)>,
}

impl Timeline {
    /// Redraws the lane's picture when the screenshot itself changes.
    pub(super) fn keep_film(&mut self, source: &std::sync::Arc<image::RgbaImage>) -> bool {
        if self
            .film
            .as_ref()
            .is_some_and(|(kept, ..)| std::sync::Arc::ptr_eq(kept, source))
        {
            return false;
        }
        // Twice the lane's height, for a sharp picture on a dense screen.
        let height = (CLIP * 2.0) as u32;
        let aspect = source.width() as f32 / source.height().max(1) as f32;
        let width = ((height as f32 * aspect).round() as u32).clamp(1, 512);
        let small = image::imageops::thumbnail(&**source, width, height);
        self.film = Some((
            source.clone(),
            rune::Pixels::from_rgba(width, height, small.into_raw()),
            aspect,
        ));
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Motion,
    Text,
}

#[derive(Clone, Copy)]
enum Grip {
    Start,
    End,
    Body(f64),
}

#[derive(Clone, Copy)]
struct Drag {
    lane: Lane,
    index: usize,
    grip: Grip,
}

impl Inspector {
    pub(in crate::capture::editor::rune_image_editor) fn playing(&self) -> bool {
        self.timeline.playing || self.transition.is_some()
    }

    pub(in crate::capture::editor::rune_image_editor) fn live(&self) -> bool {
        self.active() && (self.timeline.live || self.transition.is_some())
    }

    pub(super) fn stop_playback(&mut self) {
        if let Some(preview) = self.timeline.preview.take() {
            self.model.playhead = preview.back;
        }
        self.timeline.playing = false;
        self.timeline.live = false;
        self.transition = None;
    }

    /// Plays one stage of the selected title on the canvas, then returns to
    /// the still. False when that stage has nothing to show.
    pub(super) fn preview_title(&mut self, phase: u8) -> bool {
        let span = self
            .model
            .selected_text_segment()
            .and_then(|line| title_span(line, phase));
        self.stop_playback();
        let Some((from, to)) = span else {
            return false;
        };
        let back = self.model.playhead;
        self.seek(from);
        self.timeline.playing = true;
        self.timeline.preview = Some(TitlePreview {
            stop: to,
            rest: PREVIEW_REST,
            back,
        });
        true
    }

    pub(super) fn previewing_title(&self) -> bool {
        self.timeline.preview.is_some()
    }

    /// Plays the card's entrance or exit once over the still, so the camera
    /// and titles stay where they are and nothing jumps when it ends.
    pub(super) fn preview_transition(&mut self, exit: bool) {
        self.stop_playback();
        let effect = if exit {
            self.model.exit_animation
        } else {
            self.model.enter_animation
        };
        self.transition = (effect != MotionEdgeAnimation::None).then_some(Transition {
            exit,
            started: None,
            progress: 0.0,
        });
    }

    /// Whether the canvas shows the timeline's own frames.
    pub(in crate::capture::editor::rune_image_editor) fn plays_video(&self) -> bool {
        self.active() && self.timeline.live && self.transition.is_none()
    }

    /// The entrance or exit being shown over the still.
    pub(in crate::capture::editor::rune_image_editor) fn frame(&self) -> Option<Frame> {
        let transition = self.transition.as_ref()?;
        let effect = if transition.exit {
            self.model.exit_animation
        } else {
            self.model.enter_animation
        };
        Some(Frame {
            edge: Some((effect, transition.exit, transition.progress)),
            titles: self.still_titles(),
        })
    }

    /// Advances playback; true when a new frame is due.
    pub(in crate::capture::editor::rune_image_editor) fn tick(&mut self, now: f64) -> bool {
        if let Some(transition) = &mut self.transition {
            let started = *transition.started.get_or_insert(now);
            let seconds = self.model.edge_seconds(transition.exit).max(0.05);
            transition.progress = ((now - started) / seconds).min(1.0);
            // A short rest on the last frame shows where an exit leaves the card.
            if now - started > seconds + 0.25 {
                self.transition = None;
            }
            return true;
        }
        if !self.timeline.playing {
            return false;
        }
        let elapsed = self
            .timeline
            .last_tick
            .map_or(0.0, |last| (now - last).clamp(0.0, 0.1));
        self.timeline.last_tick = Some(now);
        if let Some(preview) = &mut self.timeline.preview {
            if self.model.playhead < preview.stop {
                self.model.playhead = (self.model.playhead + elapsed).min(preview.stop);
            } else {
                preview.rest -= elapsed;
                if preview.rest <= 0.0 {
                    self.stop_playback();
                }
            }
            return true;
        }
        self.model.playhead = (self.model.playhead + elapsed).min(self.model.duration);
        if self.model.playhead >= self.model.duration {
            self.timeline.playing = false;
        }
        true
    }

    fn seek(&mut self, time: f64) {
        self.timeline.preview = None;
        self.model.playhead = time.clamp(0.0, self.model.duration);
        self.timeline.live = true;
        self.timeline.last_tick = None;
    }

    fn time_at(&self, x: f32) -> f64 {
        f64::from(x / self.timeline.width.max(1.0)).clamp(0.0, 1.0) * self.model.duration
    }

    fn tolerance(&self) -> f64 {
        SNAP * self.model.duration / f64::from(self.timeline.width.max(1.0))
    }

    /// The clips of a lane. Lines of one title share a clip.
    fn clips(&self, lane: Lane) -> Vec<(usize, f64, f64)> {
        match lane {
            Lane::Motion => self
                .model
                .segments
                .iter()
                .enumerate()
                .map(|(i, clip)| (i, clip.start, clip.end))
                .collect(),
            Lane::Text => {
                let mut clips: Vec<(usize, f64, f64)> = Vec::new();
                for (i, line) in self.model.text_segments.iter().enumerate() {
                    if !clips
                        .iter()
                        .any(|&(_, start, end)| start == line.start && end == line.end)
                    {
                        clips.push((i, line.start, line.end));
                    }
                }
                clips
            }
        }
    }

    fn hit(&self, lane: Lane, x: f32) -> Option<Drag> {
        let width = f64::from(self.timeline.width.max(1.0));
        let x = f64::from(x);
        self.clips(lane)
            .into_iter()
            .find_map(|(index, start, end)| {
                let x0 = start / self.model.duration * width;
                let x1 = end / self.model.duration * width;
                if x < x0 || x > x1 {
                    return None;
                }
                let roomy = x1 - x0 > EDGE * 3.0;
                let grip = if roomy && x - x0 < EDGE {
                    Grip::Start
                } else if roomy && x1 - x < EDGE {
                    Grip::End
                } else {
                    Grip::Body(x / width * self.model.duration - start)
                };
                Some(Drag { lane, index, grip })
            })
    }

    /// The span a click on empty lane space would fill.
    fn add_span(&self, lane: Lane, time: f64) -> Option<(f64, f64)> {
        match lane {
            Lane::Motion => self.model.motion_add_span(time),
            Lane::Text => self.model.text_add_span(time),
        }
    }

    fn drag_to(&mut self, drag: Drag, x: f32) -> Option<usize> {
        let time = self.time_at(x);
        let tolerance = self.tolerance();
        let model = &mut self.model;
        let excluding = Some(drag.index);
        let snap = |model: &crate::recording::editor::model::MotionState, at| match drag.lane {
            Lane::Motion => model.snap_effect_time(at, tolerance, excluding),
            Lane::Text => model.snap_text_time(at, tolerance, excluding),
        };
        let (start, end) = match drag.lane {
            Lane::Motion => model.segments.get(drag.index).map(|c| (c.start, c.end))?,
            Lane::Text => model
                .text_segments
                .get(drag.index)
                .map(|c| (c.start, c.end))?,
        };
        match drag.grip {
            Grip::Start | Grip::End => {
                let (start, end) = if matches!(drag.grip, Grip::Start) {
                    (snap(model, time), end)
                } else {
                    (start, snap(model, time))
                };
                match drag.lane {
                    Lane::Motion => model.resize_segment_range(drag.index, start, end),
                    Lane::Text => model.resize_text_range(drag.index, start, end),
                }
            }
            Grip::Body(offset) => {
                let start = snap(model, time - offset);
                match drag.lane {
                    Lane::Motion => model.move_segment(drag.index, start),
                    Lane::Text => model.move_text(drag.index, start),
                }
            }
        }
        // A move may reorder the clips; the model keeps the dragged one selected.
        match drag.lane {
            Lane::Motion => model.selected,
            Lane::Text => model.selected_text,
        }
    }
}

impl State {
    pub(in crate::capture::editor::rune_image_editor) fn toggle_playback(&mut self, tx: &mut Tx) {
        self.close_menu();
        let motion = &mut self.motion;
        if motion.timeline.playing {
            motion.timeline.playing = false;
            motion.timeline.preview = None;
        } else {
            if motion.model.playhead >= motion.model.duration - 0.01 {
                motion.model.playhead = 0.0;
            }
            motion.seek(motion.model.playhead);
            motion.timeline.playing = true;
            tx.request_poll();
        }
        self.preview_dirty = true;
    }

    /// Shows what a title stage just chosen looks like.
    pub(super) fn preview_title(&mut self, phase: u8, tx: &mut Tx) {
        self.motion.preview_title(phase);
        self.preview_dirty = true;
        tx.request_poll();
    }

    fn seek(&mut self, time: f64) {
        self.motion.timeline.playing = false;
        self.motion.seek(time);
        self.preview_dirty = true;
    }

    pub(in crate::capture::editor::rune_image_editor) fn delete_clip(&mut self, tx: &mut Tx) {
        if self.motion.model.remove_selected() {
            self.motion.model.selected = None;
            self.motion.model.selected_text = None;
            self.motion.detail = false;
            self.reset_inspectors(tx);
        }
    }

    /// A right-click selects the clip under it and offers its edits.
    fn open_clip_menu(&mut self, lane: Lane, x: f32, at: PointerPress, tx: &mut Tx) {
        self.motion.clip_menu = None;
        let Some(hit) = self.motion.hit(lane, x) else {
            return;
        };
        self.close_menu();
        self.motion.timeline.hover = None;
        self.select_on_lane(lane, hit.index, tx);
        self.motion.clip_menu = Some(ClipMenu {
            at: (at.x, at.y),
            lane,
            index: hit.index,
        });
    }

    pub(in crate::capture::editor::rune_image_editor) fn close_clip_menu(&mut self) -> bool {
        self.motion.clip_menu.take().is_some()
    }

    pub(in crate::capture::editor::rune_image_editor) fn clip_menu(&self, t: &Theme) -> Vec<El> {
        let Some(ClipMenu { at, lane, index }) = self.motion.clip_menu else {
            return Vec::new();
        };
        let model = &self.motion.model;
        let (disabled, room) = match lane {
            Lane::Motion => (
                model.segments.get(index).map(|clip| clip.is_disabled),
                model.motion_duplicate_span(index).is_some(),
            ),
            Lane::Text => (
                model.text_segments.get(index).map(|line| line.is_disabled),
                model.text_duplicate_span(index).is_some(),
            ),
        };
        let Some(disabled) = disabled else {
            return Vec::new();
        };
        let items = vec![
            Item::new(
                "menu-duplicate",
                Icon::Duplicate,
                tr("Duplicate"),
                move |s: &mut State, tx: &mut Tx| {
                    let copy = match lane {
                        Lane::Motion => s.motion.model.duplicate_motion_segment(index),
                        Lane::Text => s.motion.model.duplicate_text_segment(index),
                    };
                    if let Some(copy) = copy {
                        s.select_on_lane(lane, copy, tx);
                    }
                },
            )
            .enabled(room),
            Item::new(
                "menu-hide",
                if disabled { Icon::Eye } else { Icon::EyeOff },
                tr(if disabled { "Show" } else { "Hide" }),
                move |s: &mut State, tx: &mut Tx| {
                    s.select_on_lane(lane, index, tx);
                    match lane {
                        Lane::Motion => s.motion.model.set_selected_disabled(!disabled),
                        Lane::Text => s.motion.model.set_selected_text_disabled(!disabled),
                    }
                    s.reset_inspectors(tx);
                },
            ),
            Item::new(
                "menu-delete",
                Icon::Trash,
                tr("Delete"),
                move |s: &mut State, tx: &mut Tx| {
                    s.select_on_lane(lane, index, tx);
                    s.delete_clip(tx);
                },
            )
            .danger(),
        ];
        context_menu::view(at, items, t, |s: &mut State| {
            s.motion.clip_menu = None;
        })
    }

    fn select_on_lane(&mut self, lane: Lane, index: usize, tx: &mut Tx) {
        match lane {
            Lane::Motion => {
                self.motion.tool = Some(Tool::Motion);
                self.motion.select_clip(index, true);
            }
            Lane::Text => {
                self.motion.tool = Some(Tool::Text);
                self.motion.select_text(index);
            }
        }
        self.reset_inspectors(tx);
    }

    fn drag_lane(&mut self, lane: Lane, phase: Phase, x: f32, travel: f32, tx: &mut Tx) {
        match phase {
            Phase::Down => {
                self.close_menu();
                if let Some(drag) = self.motion.hit(lane, x) {
                    self.select_on_lane(lane, drag.index, tx);
                    self.motion.timeline.drag = Some(drag);
                    return;
                }
                let time = self.motion.time_at(x);
                let added = match lane {
                    Lane::Motion => self.motion.model.add_segment_at(time),
                    Lane::Text => self.motion.model.add_text_at(time),
                };
                match added {
                    Some(index) => self.select_on_lane(lane, index, tx),
                    None => self.seek(time),
                }
                self.motion.timeline.hover = None;
            }
            Phase::Move => {
                let Some(mut drag) = self.motion.timeline.drag else {
                    return;
                };
                if travel.abs() < 3.0 {
                    return;
                }
                if let Some(index) = self.motion.drag_to(drag, x) {
                    drag.index = index;
                    self.motion.timeline.drag = Some(drag);
                    // The canvas follows the edge being moved.
                    let (start, end) = match drag.lane {
                        Lane::Motion => {
                            let clip = &self.motion.model.segments[index];
                            (clip.start, clip.end)
                        }
                        Lane::Text => {
                            let line = &self.motion.model.text_segments[index];
                            (line.start, line.end)
                        }
                    };
                    self.seek(if matches!(drag.grip, Grip::End) {
                        end
                    } else {
                        start
                    });
                }
            }
            Phase::Up => self.motion.timeline.drag = None,
        }
    }
}

/// A card entrance or exit being shown on its own.
pub(in crate::capture::editor::rune_image_editor) struct Transition {
    exit: bool,
    started: Option<f64>,
    progress: f64,
}

/// Transport, delete and the time, above the track names.
fn controls(m: &Inspector, t: &Theme) -> El {
    let ink = t.text_secondary;
    let step = |key: &'static str, name: &str, path, by: f64| {
        button(key, name, t)
            .child(icons::icon(path, 17.0, ink))
            .on_press(move |s: &mut State, _: &mut Tx| {
                let at = s.motion.model.playhead + by;
                s.seek(at);
            })
    };
    let (name, path) = if m.timeline.playing {
        (i18n::t("Pause"), Icon::Pause)
    } else {
        (i18n::t("Play"), Icon::Play)
    };
    row()
        .w_full()
        .h(RULER)
        .px(10.0)
        .gap(4.0)
        .items_center()
        .child(step(
            "timeline-back",
            &i18n::t("Back 1s"),
            Icon::SkipBack,
            -1.0,
        ))
        .child(
            button("timeline-play", &name, t)
                .child(icons::icon(path, 17.0, t.text))
                .on_press(|s: &mut State, tx: &mut Tx| s.toggle_playback(tx)),
        )
        .child(step(
            "timeline-forward",
            &i18n::t("Forward 1s"),
            Icon::SkipForward,
            1.0,
        ))
        .child(el().grow(1.0))
        .child(widgets::label(
            &clock(m.model.playhead),
            14.0,
            600.0,
            t.text,
        ))
}

/// A track's name, with a button that adds a clip to it at the playhead.
fn track_name(m: &Inspector, icon: Icon, name: &str, adds: Option<Lane>, t: &Theme) -> El {
    let mut line = row()
        .w_full()
        .h(ROW)
        .px(14.0)
        .gap(10.0)
        .items_center()
        .child(icons::icon(icon, 18.0, t.text_secondary))
        .child(widgets::label(&i18n::t(name), 13.0, 500.0, t.text))
        .child(el().grow(1.0));
    if let Some(lane) = adds {
        let free = m.add_span(lane, m.model.playhead).is_some();
        line = line.child(
            button(
                format!("timeline-add-{name}"),
                &i18n::t("Add at playhead"),
                t,
            )
            .opacity(if free { 1.0 } else { 0.3 })
            .child(icons::icon(Icon::Plus, 16.0, t.text_secondary))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let at = s.motion.model.playhead;
                let added = match lane {
                    Lane::Motion => s.motion.model.add_segment_at(at),
                    Lane::Text => s.motion.model.add_text_at(at),
                };
                if let Some(index) = added {
                    s.select_on_lane(lane, index, tx);
                }
            }),
        );
    }
    line
}

/// Follows the pointer with a line across every track.
fn following(element: El) -> El {
    element
        .cursor(Cursor::Pointer)
        .on_pointer_move_local(|s: &mut State, p, _: &mut Tx| {
            let time = s.motion.time_at(p.x);
            s.motion.timeline.scrub = Some(time);
        })
        .on_hover_change(|s: &mut State, over, _: &mut Tx| {
            if !over {
                s.motion.timeline.scrub = None;
            }
        })
}

/// Scrubs from a press or drag anywhere on the element.
fn scrubbing(element: El) -> El {
    following(element).on_drag(|s: &mut State, d, _: &mut Tx| {
        s.close_menu();
        let time = s.motion.time_at(d.x);
        s.seek(time);
    })
}

fn ruler(m: &Inspector, t: &Theme) -> El {
    scrubbing(transport::ruler(m.model.duration, m.timeline.width, t))
}

/// The clip colours, shared by a clip and the suggestion for one.
const CAMERA: u32 = 0x1d3f73;
const TITLE: u32 = 0x7c1f58;
const TRANSITION: u32 = 0x3b414b;

/// A flat clip with its name at the left.
fn block(width: f32, color: u32, name: &str, selected: bool, content: Option<El>, t: &Theme) -> El {
    let tone = tone(color, t);
    let mut body = el()
        .w(width)
        .h(CLIP)
        .radius(4.0)
        .clip_rounded(4.0)
        .fill(tone.fill)
        .inert()
        .children(content);
    if width > 26.0 {
        body = body.child(
            row()
                .absolute(8.0, 0.0)
                .size(width - 16.0, CLIP)
                .items_center()
                .child(widgets::label(name, 13.0, 600.0, tone.ink).truncate()),
        );
    }
    if selected {
        body = body.children(transport::selection(width, color, true, t));
    }
    body
}

/// The camera's travel through a clip, filled along its foot on the clip's own
/// easing curve.
fn travel(timing: MotionEffectTransformTiming, span: f64, width: f32) -> El {
    let moving = (timing.transition_duration / span.max(0.001)).clamp(0.0, 1.0) as f32 * width;
    let y = |value: f64| CLIP - 2.0 - value as f32 * (CLIP * 0.5);
    let mut line = format!("M0 {}", y(0.0));
    for step in 1..=40 {
        let p = f64::from(step) / 40.0;
        line += &format!("L{:.2} {:.2}", p as f32 * moving, y(timing.apply(p)));
    }
    line += &format!("L{width} {}", y(1.0));
    let area = format!("{line}L{width} {CLIP}L0 {CLIP}Z");
    rune::canvas(
        Shape::new()
            .fill_svg(&area, Color::srgb(0x4a86d8).alpha(0.55))
            .stroke_svg(&line, 1.0, LineCap::Round, Color::srgb(0x86b4f0))
            .view_box(width, CLIP),
    )
    .absolute(0.0, 0.0)
    .size(width, CLIP)
}

/// What a clip does to the camera.
fn change(from: MotionTransform, to: MotionTransform) -> String {
    let differs = |a: f64, b: f64| (a - b).abs() > 1e-6;
    let mut parts = Vec::new();
    if differs(from.scale, to.scale) {
        parts.push(i18n::tfmt(
            "Zoom {amount}×",
            &[("amount", &format!("{:.1}", to.scale))],
        ));
    }
    if differs(from.rotation_x, to.rotation_x)
        || differs(from.rotation_y, to.rotation_y)
        || differs(from.rotation_z, to.rotation_z)
    {
        parts.push(i18n::t("Tilt"));
    }
    if differs(from.pos_x, to.pos_x) || differs(from.pos_y, to.pos_y) {
        parts.push(i18n::t("Pan"));
    }
    if parts.is_empty() {
        i18n::t("Hold")
    } else {
        parts.join(" + ")
    }
}

/// The place a click would add a clip, in that clip's colour.
fn ghost(x: f32, width: f32, color: u32, name: &str, t: &Theme) -> El {
    let tone = wash(color, t);
    row()
        .absolute(x, 0.0)
        .size(width, CLIP)
        .radius(4.0)
        .center()
        .fill(tone.fill.alpha(0.6))
        .border(1.0, tone.edge.alpha(0.7))
        .inert()
        .child(widgets::label(
            &i18n::t(name),
            12.0,
            600.0,
            tone.ink.alpha(0.9),
        ))
}

fn lane(s: &State, lane: Lane, t: &Theme) -> El {
    let m = &s.motion;
    let (key, name, color) = match lane {
        Lane::Motion => ("timeline-motion", "+ Camera move", CAMERA),
        Lane::Text => ("timeline-text", "+ Title", TITLE),
    };
    let duration = m.model.duration.max(0.001);
    let width = m.timeline.width;
    let at = |time: f64| (time / duration) as f32 * width;
    let mut track = el()
        .key(key)
        .w_full()
        .h(ROW)
        .cursor(Cursor::Pointer)
        .on_pointer_move_local(move |s: &mut State, p, _: &mut Tx| {
            let time = s.motion.time_at(p.x);
            s.motion.timeline.hover = Some((lane, time));
            s.motion.timeline.scrub = Some(time);
        })
        .on_hover_change(move |s: &mut State, over, _: &mut Tx| {
            if !over {
                s.motion.timeline.hover = None;
                s.motion.timeline.scrub = None;
            }
        })
        .on_drag(move |s: &mut State, d, tx: &mut Tx| {
            s.drag_lane(lane, d.phase, d.x, d.dx, tx);
        })
        .on_secondary_press_local(move |s: &mut State, p, tx: &mut Tx| {
            s.open_clip_menu(lane, p.x, p.window(), tx);
        });
    for (number, (index, start, end)) in m.clips(lane).into_iter().enumerate() {
        let clip_width = (at(end - start) - 1.0).max(3.0);
        let hidden = match lane {
            Lane::Motion => m.model.segments[index].is_disabled,
            Lane::Text => m.model.text_segments[index].is_disabled,
        };
        let body = match lane {
            Lane::Motion => {
                let segment = &m.model.segments[index];
                block(
                    clip_width,
                    CAMERA,
                    &change(segment.incoming_pose(), segment.final_pose()),
                    m.model.selected == Some(index),
                    Some(travel(segment.timing, end - start, clip_width)),
                    t,
                )
            }
            Lane::Text => {
                let words: Vec<_> = m
                    .model
                    .text_segments
                    .iter()
                    .filter(|line| line.start == start && line.end == end)
                    .map(|line| line.text.as_str())
                    .collect();
                let selected = m
                    .model
                    .selected_text
                    .and_then(|i| m.model.text_segments.get(i))
                    .is_some_and(|line| line.start == start && line.end == end);
                block(clip_width, TITLE, &words.join(" "), selected, None, t)
            }
        };
        // Keyed, so one clip's place is never carried over to another.
        track = track.child(
            el().key(format!("{key}-clip-{number}"))
                .absolute(at(start), 0.0)
                .inert()
                .opacity(if hidden { 0.35 } else { 1.0 })
                .child(body),
        );
    }
    let add = m
        .timeline
        .hover
        .filter(|hover| hover.0 == lane)
        .and_then(|(_, time)| m.add_span(lane, time));
    if let Some((start, end)) = add {
        track = track.child(ghost(at(start), at(end - start), color, name, t));
    }
    track
}

/// The card's entrance and exit, at the two ends of the composition.
fn transition_lane(s: &State, t: &Theme) -> El {
    let m = &s.motion;
    let duration = m.model.duration.max(0.001);
    let width = m.timeline.width;
    let mut track = el()
        .key("timeline-transition")
        .w_full()
        .h(ROW)
        .cursor(Cursor::Pointer)
        .on_pointer_move_local(|s: &mut State, p, _: &mut Tx| {
            let time = s.motion.time_at(p.x);
            s.motion.timeline.edge_hover = Some(time > s.motion.model.duration * 0.5);
            s.motion.timeline.scrub = Some(time);
        })
        .on_hover_change(|s: &mut State, over, _: &mut Tx| {
            if !over {
                s.motion.timeline.edge_hover = None;
                s.motion.timeline.scrub = None;
            }
        })
        .on_drag(|s: &mut State, d, tx: &mut Tx| {
            if d.phase != Phase::Down {
                return;
            }
            let exit = s.motion.time_at(d.x) > s.motion.model.duration * 0.5;
            s.motion.tool = Some(Tool::Motion);
            s.motion.stage = if exit { Stage::Exit } else { Stage::Enter };
            s.motion.detail = false;
            s.motion.model.selected = None;
            s.motion.model.selected_text = None;
            s.reset_inspectors(tx);
        });
    for (exit, effect) in [
        (false, m.model.enter_animation),
        (true, m.model.exit_animation),
    ] {
        let span = (m.model.edge_seconds(exit) / duration) as f32 * width;
        let x = if exit { width - span } else { 0.0 };
        let selected = m.stage == if exit { Stage::Exit } else { Stage::Enter };
        let side = if exit { "out" } else { "in" };
        if effect != MotionEdgeAnimation::None {
            let span = span.max(3.0);
            track = track.child(
                el().key(format!("timeline-edge-{side}"))
                    .absolute(x, 0.0)
                    .inert()
                    .child(block(
                        span,
                        TRANSITION,
                        &i18n::tfmt(
                            if exit { "{effect} out" } else { "{effect} in" },
                            &[("effect", &i18n::t(effect_label(effect)))],
                        ),
                        selected,
                        Some(
                            el().absolute(0.0, CLIP - 6.0)
                                .size(span, 6.0)
                                .fill(tone(TRANSITION, t).ink.alpha(0.18)),
                        ),
                        t,
                    )),
            );
        } else if m.timeline.edge_hover == Some(exit) {
            let name = if exit { "+ Exit" } else { "+ Enter" };
            track = track.child(ghost(x, span, TRANSITION, name, t));
        }
    }
    track
}

/// The screenshot, as long as the composition.
fn source_lane(s: &State, t: &Theme) -> El {
    let width = s.motion.timeline.width;
    let mut film = el().absolute(0.0, 0.0).size(width, CLIP);
    if let Some((_, pixels, aspect)) = &s.motion.timeline.film {
        let frame = (CLIP * aspect).clamp(24.0, 90.0);
        film = film.children((0..(width / frame).ceil() as usize).map(|i| {
            el().key(format!("timeline-film-{i}"))
                .absolute(i as f32 * frame, 0.0)
                .size(frame, CLIP)
                .pixels_fit(pixels, SurfaceFit::Fill)
                .opacity(0.45)
        }));
    }
    scrubbing(el().key("timeline-source").w_full().h(ROW)).child(
        el().absolute(0.0, 1.0).inert().child(block(
            width,
            0x23272e,
            &i18n::t("Screenshot"),
            false,
            Some(film),
            t,
        )),
    )
}

pub(in crate::capture::editor::rune_image_editor) fn dock(s: &State, t: &Theme) -> El {
    let m = &s.motion;
    let width = m.timeline.width;
    let duration = m.model.duration.max(0.001);
    let x = (m.model.playhead / duration) as f32 * width;
    let height = RULER + ROW * 4.0 + FOOT;
    let names = col()
        .w(GUTTER)
        .h(height)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.border)
        .child(controls(m, t))
        .child(track_name(
            m,
            Icon::MotionText,
            "Titles",
            Some(Lane::Text),
            t,
        ))
        .child(track_name(m, Icon::Enter, "Transitions", None, t))
        .child(track_name(m, Icon::Motion, "Camera", Some(Lane::Motion), t))
        .child(track_name(m, Icon::Image, "Screenshot", None, t));
    let mut tracks = el()
        .key("timeline-tracks")
        .grow(1.0)
        .w(0.0)
        .h(height)
        .clip_rounded(0.0)
        .fill(t.bg)
        .on_layout_tx(|s: &mut State, rect, tx: &mut Tx| {
            if (s.motion.timeline.width - rect[2]).abs() > 0.5 {
                s.motion.timeline.width = rect[2];
                tx.request_poll();
            }
        });
    if width > 0.0 {
        tracks = tracks.child(
            col()
                .absolute(0.0, 0.0)
                .w(width)
                .child(ruler(m, t))
                .child(lane(s, Lane::Text, t))
                .child(transition_lane(s, t))
                .child(lane(s, Lane::Motion, t))
                .child(source_lane(s, t)),
        );
        if let Some(time) = m.timeline.scrub {
            tracks = tracks.child(
                el().key("timeline-pointer")
                    .absolute((time / duration) as f32 * width - 0.5, 0.0)
                    .size(1.0, height)
                    .fill(t.text.alpha(0.22))
                    .inert(),
            );
        }
        tracks = transport::playhead(tracks, x, height);
    }
    row()
        .key("motion-timeline")
        .w_full()
        .shrink()
        .h(height)
        .fill(t.panel)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(names)
        .child(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::rune_image_editor::{on_key, view, DEFAULT_HEIGHT, DEFAULT_WIDTH};
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    fn picture() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("apexshot-rune-menus-{}.png", std::process::id()))
    }

    fn runtime() -> Runtime<State> {
        let path = picture();
        image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 90, 160, 255]))
            .save(&path)
            .unwrap();
        let state = State::load(Some(path)).unwrap();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        settle(&mut rt);
        rt
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..2 {
            rt.invalidate();
            rt.frame(0.016);
        }
    }

    fn right_click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key}"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(rt);
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        rt.click(key);
        settle(rt);
        assert!(rt.find("context-menu").is_none(), "{key} left the menu up");
    }

    #[test]
    fn the_screenshot_lane_keeps_still_while_the_composition_plays() {
        let mut rt = runtime();
        let mut now = 1.0;
        let mut poll = |rt: &mut Runtime<State>| {
            now += 0.1;
            rt.update(|s, tx| {
                crate::capture::editor::rune_image_editor::poll(s, now, tx);
            });
        };
        poll(&mut rt);
        let film = |s: &State| {
            let (_, pixels, _) = s.motion.timeline.film.as_ref().expect("a picture");
            pixels
                .with_rgba(|width, height, rgba| (width, height, rgba.to_vec()))
                .unwrap()
        };
        let still = film(&rt.state);
        // The screenshot itself, whatever stands round it on the canvas.
        assert!(still.2.chunks(4).all(|pixel| pixel == [40, 90, 160, 255]));
        rt.click("timeline-add-Camera");
        rt.update(|s, tx| s.toggle_playback(tx));
        for _ in 0..5 {
            poll(&mut rt);
        }
        assert!(rt.state.motion.timeline.playing);
        assert_eq!(film(&rt.state), still);
    }

    #[test]
    fn a_new_clip_puts_the_playhead_at_its_start() {
        let mut rt = runtime();
        let playhead = |s: &State| s.motion.model.playhead;
        rt.click("timeline-add-Titles");
        settle(&mut rt);
        let line = rt.state.motion.model.selected_text_segment().unwrap();
        assert_eq!(playhead(&rt.state), line.start);
        rt.click("timeline-add-Camera");
        settle(&mut rt);
        let clip = rt.state.motion.model.selected_segment().unwrap();
        assert_eq!(playhead(&rt.state), clip.start);
        // A press on an empty part of a track adds there too.
        rt.update(|s, tx| {
            let x = s.motion.timeline.width * 0.6;
            s.drag_lane(Lane::Text, Phase::Down, x, 0.0, tx);
            s.drag_lane(Lane::Text, Phase::Up, x, 0.0, tx);
        });
        let line = rt.state.motion.model.selected_text_segment().unwrap();
        assert!(line.start > 1.0);
        assert_eq!(playhead(&rt.state), line.start);
    }

    #[test]
    fn a_right_click_offers_duplicate_hide_and_delete_on_both_lanes() {
        let mut rt = runtime();
        for (lane, add) in [
            (Lane::Motion, "motion-add"),
            (Lane::Text, "motion-text-add"),
        ] {
            if lane == Lane::Text {
                rt.click("motion-text-tab");
                settle(&mut rt);
            }
            rt.click(add);
            settle(&mut rt);
            let (key, count): (_, fn(&State) -> usize) = match lane {
                Lane::Motion => ("timeline-motion-clip-0", |s| s.motion.model.segments.len()),
                Lane::Text => ("timeline-text-clip-0", |s| {
                    s.motion.model.text_segments.len()
                }),
            };
            let hidden = |s: &State| match lane {
                Lane::Motion => s.motion.model.segments[0].is_disabled,
                Lane::Text => s.motion.model.text_segments[0].is_disabled,
            };
            assert_eq!(count(&rt.state), 1);

            right_click(&mut rt, key);
            for row in ["menu-duplicate", "menu-hide", "menu-delete"] {
                assert!(rt.find(row).is_some(), "{row}");
            }
            press(&mut rt, "menu-hide");
            assert!(hidden(&rt.state));
            right_click(&mut rt, key);
            press(&mut rt, "menu-hide");
            assert!(!hidden(&rt.state));

            right_click(&mut rt, key);
            press(&mut rt, "menu-duplicate");
            assert_eq!(count(&rt.state), 2);
            right_click(&mut rt, key);
            press(&mut rt, "menu-delete");
            assert_eq!(count(&rt.state), 1);

            // Keys stay with the menu; Escape closes it.
            right_click(&mut rt, key);
            for (key, taken) in [(Key::Delete, false), (Key::Escape, true)] {
                let event = KeyEvent {
                    key,
                    mods: Mods::default(),
                };
                assert_eq!(on_key(&mut rt.state, &event, &mut Tx::default()), taken);
                settle(&mut rt);
            }
            assert!(rt.find("context-menu").is_none());
            assert_eq!(count(&rt.state), 1);
        }
    }
}

#[cfg(test)]
mod title_preview_tests {
    use super::*;

    /// A title from 1 to 4 seconds with an effect in every stage.
    fn inspector() -> Inspector {
        let mut m = Inspector {
            tool: Some(Tool::Text),
            ..Inspector::default()
        };
        let index = m.model.add_text_at(1.0).unwrap();
        m.model.set_text_range(index, 1.0, 4.0);
        let line = &mut m.model.text_segments[index];
        line.animation = MotionTextAnimation::Fade;
        line.format.emphasis_animation = MotionTextAnimation::Pulse;
        line.format.emphasis_duration = 2.0;
        line.format.exit_animation = MotionTextAnimation::Fade;
        m.model.playhead = 1.0;
        m
    }

    #[test]
    fn a_chosen_title_stage_plays_and_returns_to_the_still() {
        for phase in 0..3 {
            let mut m = inspector();
            assert!(m.preview_title(phase), "stage {phase}");
            assert!(m.live() && m.playing(), "stage {phase}");
            let (mut now, mut furthest) = (0.0, 0.0_f64);
            while m.tick(now) {
                furthest = furthest.max(m.model.playhead);
                now += 0.05;
                assert!(now < 10.0, "stage {phase} never ends");
            }
            assert!(furthest > 1.5, "stage {phase} stopped at {furthest}");
            assert!(!m.live() && !m.playing(), "stage {phase}");
            assert_eq!(m.model.playhead, 1.0, "stage {phase}");
        }
    }

    #[test]
    fn a_stage_without_an_effect_plays_nothing() {
        let mut m = inspector();
        m.model.text_segments[0].animation = MotionTextAnimation::None;
        assert!(!m.preview_title(0));
        assert!(!m.live() && !m.playing());
    }
}
