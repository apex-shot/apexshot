//! The Motion timeline: transport, ruler and the source, motion and text lanes.
//! It edits the same `MotionState` ranges as the GTK timeline.

use rune::{col, el, row, Color, Cursor, El, LineCap, Phase, Shape, SurfaceFit, Tx};

use super::{icons, widgets, Icon, Inspector, Stage, State, Theme, Tool};
use crate::capture::editor::rune_image_editor::render::Frame;
use crate::capture::editor::rune_image_editor::theme::SIDEBAR_WIDTH;
use crate::capture::editor::window::font_previews::effect_label;
use crate::recording::editor::model::{
    MotionEdgeAnimation, MotionEffectTransformTiming, MotionTransform,
};

const RULER: f32 = 42.0;
const ROW: f32 = 46.0;
/// Clips of neighbouring tracks meet, parted only by the track line.
const CLIP: f32 = ROW - 1.0;
const FOOT: f32 = 14.0;
/// The track names line up with the sidebar above them.
const GUTTER: f32 = SIDEBAR_WIDTH;
const PLAYHEAD: u32 = 0x1a88ff;
/// How close to a clip's end a press trims it.
const EDGE: f64 = 9.0;
/// Snapping distance, in points.
const SNAP: f64 = 8.0;
#[derive(Default)]
pub(in crate::capture::editor::rune_image_editor) struct Timeline {
    pub(super) playing: bool,
    /// The canvas shows the frame at the playhead, not the edited still.
    pub(super) live: bool,
    last_tick: Option<f64>,
    width: f32,
    hover: Option<(Lane, f64)>,
    /// Which end of the transition row is under the pointer; true for exit.
    edge_hover: Option<bool>,
    /// The time under the pointer.
    scrub: Option<f64>,
    drag: Option<Drag>,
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
        self.timeline.playing = false;
        self.timeline.live = false;
        self.transition = None;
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

    /// What the worker needs to draw the frame at the playhead.
    pub(in crate::capture::editor::rune_image_editor) fn frame(&self) -> Option<Frame> {
        if let Some(transition) = &self.transition {
            let effect = if transition.exit {
                self.model.exit_animation
            } else {
                self.model.enter_animation
            };
            return Some(Frame {
                edge: Some((effect, transition.exit, transition.progress)),
                titles: self.still_titles(),
            });
        }
        self.live().then(|| Frame {
            edge: crate::capture::editor::window::motion_render::edge_at(
                &self.model,
                self.model.playhead,
            ),
            titles: self.titles().cloned(),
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
        self.model.playhead = (self.model.playhead + elapsed).min(self.model.duration);
        if self.model.playhead >= self.model.duration {
            self.timeline.playing = false;
        }
        true
    }

    fn seek(&mut self, time: f64) {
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

fn clock(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}",
        hundredths / 6000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

fn filled(path: &'static str, size: f32, color: Color) -> El {
    rune::canvas(Shape::new().fill_svg(path, color).view_box(24.0, 24.0)).size(size, size)
}

fn button(key: impl Into<String>, name: &'static str, t: &Theme) -> El {
    el().key(key.into())
        .role("button")
        .label(name)
        .help(name)
        .focusable(true)
        .size(32.0, 32.0)
        .radius(7.0)
        .center()
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
}

/// Transport, delete and the time, above the track names.
fn controls(m: &Inspector, t: &Theme) -> El {
    let ink = t.text_secondary;
    let step = |key: &'static str, name, path, by: f64| {
        button(key, name, t)
            .child(filled(path, 17.0, ink))
            .on_press(move |s: &mut State, _: &mut Tx| {
                let at = s.motion.model.playhead + by;
                s.seek(at);
            })
    };
    let (name, path) = if m.timeline.playing {
        ("Pause", "M6 4h4v16H6zM14 4h4v16h-4z")
    } else {
        ("Play", "M7 4l13 8l-13 8z")
    };
    row()
        .w_full()
        .h(RULER)
        .px(10.0)
        .gap(4.0)
        .items_center()
        .child(step(
            "timeline-back",
            "Back 1s",
            "M5 5h3v14H5zM20 5v14l-10-7z",
            -1.0,
        ))
        .child(
            button("timeline-play", name, t)
                .child(filled(path, 17.0, t.text))
                .on_press(|s: &mut State, tx: &mut Tx| s.toggle_playback(tx)),
        )
        .child(step(
            "timeline-forward",
            "Forward 1s",
            "M16 5h3v14h-3zM4 5l10 7l-10 7z",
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
        .child(widgets::label(name, 13.0, 500.0, t.text))
        .child(el().grow(1.0));
    if let Some(lane) = adds {
        let free = m.add_span(lane, m.model.playhead).is_some();
        line = line.child(
            button(format!("timeline-add-{name}"), "Add at playhead", t)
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
    let duration = m.model.duration.max(0.001);
    let width = m.timeline.width;
    let major = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0]
        .into_iter()
        .find(|step| duration / step <= 14.0)
        .unwrap_or(60.0);
    let mut ruler = el().key("timeline-ruler").w_full().h(RULER);
    let minor = major / 5.0;
    for step in 0..=(duration / minor + 1e-6) as usize {
        let at = step as f64 * minor;
        let x = ((at / duration) as f32 * width).min(width - 1.0);
        let strong = step % 5 == 0;
        let height = if strong { 11.0 } else { 5.0 };
        ruler = ruler.child(
            el().absolute(x, RULER - height)
                .size(1.0, height)
                .fill(t.text.alpha(if strong { 0.22 } else { 0.12 })),
        );
        if strong && x + 48.0 < width {
            let seconds = at.round() as u64;
            ruler = ruler.child(row().absolute(x + 6.0, 13.0).child(widgets::label(
                &format!("{:02}:{:02}", seconds / 60, seconds % 60),
                12.0,
                500.0,
                t.text_secondary,
            )));
        }
    }
    scrubbing(ruler)
}

/// The clip colours, shared by a clip and the suggestion for one.
const CAMERA: u32 = 0x1d3f73;
const TITLE: u32 = 0x7c1f58;
const TRANSITION: u32 = 0x3b414b;

/// A paler shade of a clip's colour, for its outline.
fn pale(color: u32) -> Color {
    let channel = |shift: u32| {
        let value = (color >> shift) & 0xff;
        value + (255 - value) * 55 / 100
    };
    Color::srgb((channel(16) << 16) | (channel(8) << 8) | channel(0))
}

/// A flat clip with its name at the left.
fn block(width: f32, color: u32, name: &str, selected: bool, content: Option<El>) -> El {
    let mut body = el()
        .w(width)
        .h(CLIP)
        .radius(4.0)
        .clip_rounded(4.0)
        .fill(Color::srgb(color))
        .inert()
        .children(content);
    if width > 26.0 {
        body = body.child(
            row()
                .absolute(8.0, 0.0)
                .size(width - 16.0, CLIP)
                .items_center()
                .child(widgets::label(name, 13.0, 600.0, Color::WHITE).truncate()),
        );
    }
    if selected {
        body = body.child(
            el().absolute(0.0, 0.0)
                .size(width, CLIP)
                .radius(4.0)
                .border(1.5, pale(color)),
        );
        if width > 24.0 {
            for at in [2.0, width - 5.0] {
                body = body.child(
                    el().absolute(at, 6.0)
                        .size(3.0, CLIP - 12.0)
                        .radius(1.5)
                        .fill(Color::WHITE),
                );
            }
        }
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
        parts.push(format!("Zoom {:.1}×", to.scale));
    }
    if differs(from.rotation_x, to.rotation_x)
        || differs(from.rotation_y, to.rotation_y)
        || differs(from.rotation_z, to.rotation_z)
    {
        parts.push("Tilt".to_owned());
    }
    if differs(from.pos_x, to.pos_x) || differs(from.pos_y, to.pos_y) {
        parts.push("Pan".to_owned());
    }
    if parts.is_empty() {
        "Hold".to_owned()
    } else {
        parts.join(" + ")
    }
}

/// The place a click would add a clip, in that clip's colour.
fn ghost(x: f32, width: f32, color: u32, name: &str) -> El {
    row()
        .absolute(x, 0.0)
        .size(width, CLIP)
        .radius(4.0)
        .center()
        .fill(Color::srgb(color).alpha(0.6))
        .border(1.0, pale(color).alpha(0.7))
        .inert()
        .child(widgets::label(name, 12.0, 600.0, Color::WHITE.alpha(0.9)))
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
        });
    for (number, (index, start, end)) in m.clips(lane).into_iter().enumerate() {
        let clip_width = (at(end - start) - 1.0).max(3.0);
        let body = match lane {
            Lane::Motion => {
                let segment = &m.model.segments[index];
                block(
                    clip_width,
                    CAMERA,
                    &change(segment.incoming_pose(), segment.final_pose()),
                    m.model.selected == Some(index),
                    Some(travel(segment.timing, end - start, clip_width)),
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
                block(clip_width, TITLE, &words.join(" "), selected, None)
            }
        };
        // Keyed, so one clip's place is never carried over to another.
        track = track.child(
            el().key(format!("{key}-clip-{number}"))
                .absolute(at(start), 0.0)
                .inert()
                .child(body),
        );
    }
    let add = m
        .timeline
        .hover
        .filter(|hover| hover.0 == lane)
        .and_then(|(_, time)| m.add_span(lane, time));
    if let Some((start, end)) = add {
        track = track.child(ghost(at(start), at(end - start), color, name));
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
                        &format!("{} {side}", effect_label(effect)),
                        selected,
                        Some(
                            el().absolute(0.0, CLIP - 6.0)
                                .size(span, 6.0)
                                .fill(Color::WHITE.alpha(0.18)),
                        ),
                    )),
            );
        } else if m.timeline.edge_hover == Some(exit) {
            let name = if exit { "+ Exit" } else { "+ Enter" };
            track = track.child(ghost(x, span, TRANSITION, name));
        }
    }
    track
}

/// The screenshot, as long as the composition.
fn source_lane(s: &State) -> El {
    let width = s.motion.timeline.width;
    let (w, h) = s.preview_size;
    let frame = (CLIP * w / h.max(1.0)).clamp(24.0, 90.0);
    let strip: Vec<El> = (0..(width / frame).ceil() as usize)
        .map(|i| {
            el().absolute(i as f32 * frame, 0.0)
                .size(frame, CLIP)
                .pixels_fit(&s.pixels, SurfaceFit::Fill)
                .opacity(0.45)
        })
        .collect();
    let film = el().absolute(0.0, 0.0).size(width, CLIP).children(strip);
    scrubbing(el().key("timeline-source").w_full().h(ROW)).child(
        el().absolute(0.0, 1.0).inert().child(block(
            width,
            0x23272e,
            "Screenshot",
            false,
            Some(film),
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
                .child(source_lane(s)),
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
        tracks = tracks
            .child(
                el().key("timeline-playhead")
                    .absolute(x - 1.0, 18.0)
                    .size(2.0, height - 18.0)
                    .fill(Color::srgb(PLAYHEAD))
                    .inert(),
            )
            .child(
                rune::canvas(
                    Shape::new()
                        .fill_svg(
                            "M2 0h7a2 2 0 012 2v7l-5.5 5L0 9V2a2 2 0 012-2z",
                            Color::srgb(PLAYHEAD),
                        )
                        .view_box(11.0, 14.0),
                )
                .key("timeline-head")
                .absolute(x - 7.0, 6.0)
                .size(14.0, 18.0)
                .inert(),
            );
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
