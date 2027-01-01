use super::{
    context::Target,
    sequence,
    theme::Theme,
    transport::{button, clock, playhead, selection, tone, wash, CLIP, FOOT, GUTTER, ROW, RULER},
    widgets::{label, text_button, value_field},
    AudioMode, Clip, Editor, VideoEditState,
};
const EDIT: f32 = RULER;
const CAMERA: f32 = EDIT + ROW;
/// Where the tracks under the camera sit; some exist only when in use.
struct Lanes {
    webcam: Option<f32>,
    redact: Option<f32>,
    sound: f32,
    music: Option<f32>,
    end: f32,
}

fn lanes(c: &Clip) -> Lanes {
    let mut y = CAMERA + ROW;
    let mut lane = |wanted: bool| {
        wanted.then(|| {
            y += ROW;
            y - ROW
        })
    };
    let webcam = lane(c.camera.model.has_track());
    let redact =
        lane(!c.model.redactions.is_empty() || c.scanning() || c.tool == super::view::Tool::Redact);
    let sound = lane(true).unwrap_or_default();
    let music = lane(c.music.is_some());
    Lanes {
        webcam,
        redact,
        sound,
        music,
        end: y,
    }
}
/// The blue the motion timeline gives its camera moves.
const CLIP_BLUE: u32 = 0x1d3f73;
const SOUND_GREEN: u32 = 0x0c3a2a;
const MUSIC_PURPLE: u32 = 0x2a2154;
const SILENT_SLATE: u32 = 0x1b2421;
use crate::capture::editor::rune_image_editor::icons::{self, Icon};
use crate::recording::editor::{
    model::ZoomMode,
    redaction::{redaction_group_kind_phrase, MaskEdge},
};
use rune::{col, el, row, Color, Cursor, El, Phase, SurfaceFit, Tx, WheelEvent};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drag {
    Start,
    End,
    /// One end of the selected clip, held by its grip.
    Resize {
        index: usize,
        left: bool,
        origin: f32,
        from: f64,
        /// Source seconds per point when the drag began, so the clip does not
        /// run away as the timeline rescales under it.
        rate: f64,
    },
    Scrub,
    SeekEdit,
    /// One end of a stretch of masks, trimmed when the pointer lifts.
    Redact {
        start: f64,
        end: f64,
        left: bool,
        to: f64,
    },
    Arrange {
        index: usize,
        origin: f32,
        target: usize,
    },
    Zoom {
        index: usize,
        origin: f32,
        start: f64,
        end: f64,
        edge: Edge,
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edge {
    Left,
    Right,
    Body,
}

fn hit(x: f32, start: f32, end: f32) -> Drag {
    let left = (x - start).abs();
    let right = (x - end).abs();
    if left.min(right) > 10.0 {
        Drag::Scrub
    } else if left <= right {
        Drag::Start
    } else {
        Drag::End
    }
}

fn seconds(x: f32, width: f32, duration: f64) -> f64 {
    (x / width.max(1.0)).clamp(0.0, 1.0) as f64 * duration
}

/// The timeline's zoom for a project's `timeline_scale`: fitted at 0, eight
/// times closer at 100, as in the full editor.
fn factor(scale: f64) -> f64 {
    1.0 + scale.clamp(0.0, 100.0) / 100.0 * 7.0
}

/// The part of the timeline on screen, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    /// How wide the whole timeline is drawn.
    pub content: f32,
    /// How far it is scrolled.
    pub offset: f32,
}

impl Clip {
    pub(super) fn timeline_factor(&self) -> f32 {
        factor(self.model.timeline_scale) as f32
    }

    /// The seconds the whole timeline spans.
    fn timeline_duration(&self) -> f64 {
        if self.trimming {
            self.model.source_duration()
        } else {
            self.model.composition_duration()
        }
        .max(0.001)
    }

    /// The seconds on screen and the first of them.
    fn timeline_span(&self) -> (f64, f64) {
        let duration = self.timeline_duration();
        let visible = duration / factor(self.model.timeline_scale);
        let start = self
            .model
            .timeline_scroll_seconds
            .clamp(0.0, duration - visible);
        (start, visible)
    }

    pub(super) fn timeline_view(&self, width: f32) -> View {
        let content = width * self.timeline_factor();
        let (start, _) = self.timeline_span();
        View {
            content,
            offset: (start / self.timeline_duration()) as f32 * content,
        }
    }

    /// Scroll so that `offset` points of the timeline are left of the screen.
    fn scroll_timeline(&mut self, offset: f32, width: f32) {
        let content = width * self.timeline_factor();
        let offset = offset.clamp(0.0, (content - width).max(0.0));
        self.model.timeline_scroll_seconds =
            f64::from(offset / content.max(1.0)) * self.timeline_duration();
    }

    /// Zoom around the playhead, or around the middle when it is off screen.
    fn zoom_timeline(&mut self, scale: f64) {
        let (start, visible) = self.timeline_span();
        let playhead = if self.trimming {
            self.source_time
        } else {
            self.model.playhead_seconds
        };
        let anchor = if (start..=start + visible).contains(&playhead) {
            playhead
        } else {
            start + visible / 2.0
        };
        let along = (anchor - start) / visible.max(1e-6);
        self.model.timeline_scale = scale.clamp(0.0, 100.0);
        let next = self.timeline_duration() / factor(self.model.timeline_scale);
        self.model.timeline_scroll_seconds =
            (anchor - along * next).clamp(0.0, self.timeline_duration() - next);
    }

    /// Scroll a zoomed timeline to the playhead once it leaves the screen.
    pub(super) fn reveal_playhead(&mut self) {
        if self.model.timeline_scale <= 0.0 {
            return;
        }
        let (start, visible) = self.timeline_span();
        let playhead = if self.trimming {
            self.source_time
        } else {
            self.model.playhead_seconds
        };
        if playhead < start || playhead > start + visible {
            self.model.timeline_scroll_seconds =
                (playhead - visible * 0.1).clamp(0.0, self.timeline_duration() - visible);
        }
    }

    pub(super) fn toggle_trim(&mut self) {
        self.pause();
        self.model.set_add_zoom_tool(false);
        self.model.selected_zoom = None;
        self.trimming = !self.trimming;
        if !self.trimming {
            self.seek_edit(self.model.playhead_seconds);
        }
    }
    pub(super) fn trim(&mut self, start: bool, at: f64) {
        if start {
            self.model.set_trim_start(at);
        } else {
            self.model.set_trim_end(at);
        }
        sequence::pack(&mut self.model);
        self.seek(if start {
            self.model.trim_start_seconds
        } else {
            self.model.trim_end_seconds
        });
    }

    /// Move one end of a clip: the recording's trim at the outer ends, the
    /// shared cut between two clips inside.
    fn resize(&mut self, index: usize, left: bool, source: f64) {
        // Past the end of the recording the model would hold the last frame,
        // which only the full editor can show and save.
        let source = source.min(self.model.metadata.duration_seconds);
        let last = self.model.cuts.len();
        match (left, index) {
            (true, 0) => self.model.set_trim_start(source),
            (true, _) => self.model.move_cut(index - 1, source),
            (false, i) if i == last => self.model.set_trim_end(source),
            (false, i) => self.model.move_cut(i, source),
        }
        sequence::pack(&mut self.model);
        let (start, end) = self.model.segment_boundaries()[index];
        self.seek(if left { start } else { end });
    }

    fn begin_drag(&mut self, x: f32, y: f32, width: f32) -> Drag {
        self.pause();
        let duration = self.model.composition_duration();
        let at = seconds(x, width, duration);
        let below = lanes(self);
        if !self.trimming && y >= below.sound {
            let pick = if below.music.is_some_and(|top| y >= top) {
                super::audio::Pick::Music
            } else {
                super::audio::Pick::Voice(edit_index(&self.model, at))
            };
            self.pick_sound(pick);
            return Drag::SeekEdit;
        }
        if !self.trimming && below.redact.is_some_and(|top| y >= top) {
            if self.scanning() {
                // The lane is being rebuilt, so there is no stretch to pick.
                self.tool = super::view::Tool::Redact;
                return Drag::SeekEdit;
            }
            let near = 9.0 / f64::from(width.max(1.0)) * duration;
            let found = super::redact::groups(&self.model)
                .into_iter()
                .find(|g| at >= g.start - near && at <= g.end + near);
            self.tool = super::view::Tool::Redact;
            let Some(group) = found else {
                self.clear_picks();
                return Drag::SeekEdit;
            };
            self.pick_redaction(group.start, group.end, None);
            let (from_start, from_end) = ((at - group.start).abs(), (group.end - at).abs());
            if from_start.min(from_end) > near {
                return Drag::SeekEdit;
            }
            let left = from_start <= from_end;
            return Drag::Redact {
                start: group.start,
                end: group.end,
                left,
                to: if left { group.start } else { group.end },
            };
        }
        if !self.trimming && below.webcam.is_some_and(|top| y >= top && y < top + ROW) {
            self.tool = super::view::Tool::Webcam;
            self.select_camera(super::webcam_ui::lane_selection(self, at));
            return Drag::SeekEdit;
        }
        if y >= EDIT {
            self.clear_picks();
        }
        let m = &mut self.model;
        if self.trimming {
            if y < EDIT {
                return Drag::Scrub;
            }
            m.selected_zoom = None;
            let scale = width / m.source_duration() as f32;
            return hit(
                x,
                m.trim_start_seconds as f32 * scale,
                m.trim_end_seconds as f32 * scale,
            );
        }
        if y >= CAMERA {
            self.tool = super::view::Tool::Camera;
            m.selected_zoom = m.zoom_clip_index_at(at);
            if m.selected_zoom.is_none() && m.is_pasting_clip() {
                m.paste_clipboard_at(paste_time(m, x, width));
                return Drag::SeekEdit;
            }
            if let Some(index) = m.selected_zoom {
                m.selected_segment = None;
                let z = &m.zoom_clips[index];
                let left = (at - z.start) / duration * width as f64;
                let right = (z.end - at) / duration * width as f64;
                let edge = if left.min(right) > 7.0 {
                    Edge::Body
                } else if left <= right {
                    Edge::Left
                } else {
                    Edge::Right
                };
                return Drag::Zoom {
                    index,
                    origin: x,
                    start: z.start,
                    end: z.end,
                    edge,
                };
            }
        } else if y >= EDIT {
            let index = edit_index(m, at);
            if m.selected_segment == Some(index) {
                let scale = f64::from(width) / duration;
                let speed = m.segment_speed(index);
                let (a, b) = m.segment_boundaries()[index];
                let start = m.segment_start(index) * scale;
                let end = start + (b - a) / speed * scale;
                let grip = hit(x, start as f32, end as f32);
                if grip != Drag::Scrub {
                    let left = grip == Drag::Start;
                    return Drag::Resize {
                        index,
                        left,
                        origin: x,
                        from: if left { a } else { b },
                        rate: speed / scale,
                    };
                }
            }
            m.selected_segment = Some(index);
            m.selected_zoom = None;
            return Drag::Arrange {
                index,
                origin: x,
                target: index,
            };
        }
        Drag::SeekEdit
    }

    /// What a right-click at `(x, y)` acts on. Selection follows the hit, so
    /// the menu acts on what the lane shows selected.
    pub(super) fn menu_target(&mut self, x: f32, y: f32, width: f32) -> Option<Target> {
        let below = lanes(self);
        if self.trimming || y < EDIT || y >= below.sound || width <= 0.0 {
            return None;
        }
        let duration = self.model.composition_duration();
        let at = seconds(x, width, duration);
        if below.redact.is_some_and(|top| y >= top) {
            if self.scanning() {
                self.tool = super::view::Tool::Redact;
                return Some(Target::RedactLane);
            }
            let near = 9.0 / f64::from(width) * duration;
            let found = super::redact::groups(&self.model)
                .into_iter()
                .find(|g| at >= g.start - near && at <= g.end + near);
            self.tool = super::view::Tool::Redact;
            return Some(match found {
                Some(group) => {
                    self.pick_redaction(group.start, group.end, None);
                    Target::Masks(group.masks)
                }
                None => {
                    self.clear_picks();
                    Target::RedactLane
                }
            });
        }
        if below.webcam.is_some_and(|top| y >= top && y < top + ROW) {
            let index = super::webcam_ui::lane_selection(self, at);
            self.tool = super::view::Tool::Webcam;
            self.select_camera(index);
            // The menu only deletes, and a recorded camera can't be deleted.
            let deletes = index != super::webcam_ui::WHOLE_CLIP || self.model.webcam_clip.is_some();
            return deletes.then_some(Target::Webcam(index));
        }
        if y >= CAMERA {
            let index = self.model.zoom_clip_index_at(at)?;
            self.clear_picks();
            self.tool = super::view::Tool::Camera;
            self.model.selected_segment = None;
            self.model.selected_zoom = Some(index);
            return Some(Target::Zoom(index));
        }
        let m = &self.model;
        let index = m
            .placed_segment_slots()
            .into_iter()
            .find(|&(i, start, a, b)| at >= start && at <= start + (b - a) / m.segment_speed(i))
            .map(|slot| slot.0)?;
        self.clear_picks();
        self.model.selected_zoom = None;
        self.model.selected_segment = Some(index);
        Some(Target::Video(index))
    }

    fn drag_at(&mut self, phase: Phase, x: f32, y: f32, width: f32) {
        if phase == Phase::Down {
            self.drag = Some(self.begin_drag(x, y, width));
        }
        let duration = self.model.composition_duration();
        let at = seconds(x, width, duration);
        let source = seconds(x, width, self.model.source_duration());
        match self.drag {
            Some(Drag::Start) => self.trim(true, source),
            Some(Drag::End) => self.trim(false, source),
            Some(Drag::Scrub) => self.select_source(source),
            Some(Drag::Resize {
                index,
                left,
                origin,
                from,
                rate,
            }) => {
                if (x - origin).abs() >= 2.0 {
                    self.resize(index, left, from + f64::from(x - origin) * rate);
                }
            }
            Some(Drag::SeekEdit) => self.seek_edit(at),
            Some(Drag::Redact {
                start, end, left, ..
            }) => {
                self.drag = Some(Drag::Redact {
                    start,
                    end,
                    left,
                    to: at,
                });
                let moved = (at - if left { start } else { end }).abs()
                    > 3.0 / f64::from(width.max(1.0)) * duration;
                if phase == Phase::Up && moved {
                    let masks = super::redact::groups(&self.model)
                        .into_iter()
                        .find(|g| (g.start - start).abs() < 1e-6)
                        .map(|g| g.masks);
                    if let Some(masks) = masks {
                        let edge = if left { MaskEdge::Start } else { MaskEdge::End };
                        self.trim_masks(&masks, edge, at);
                    }
                }
            }
            Some(Drag::Arrange { index, origin, .. }) => {
                if (x - origin).abs() < 4.0 {
                    self.drag = Some(Drag::Arrange {
                        index,
                        origin,
                        target: index,
                    });
                    self.seek_edit(at);
                } else {
                    let target = edit_index(&self.model, at);
                    self.drag = Some(Drag::Arrange {
                        index,
                        origin,
                        target,
                    });
                    if phase == Phase::Up && target != index {
                        self.reorder(index, target);
                    }
                }
            }
            Some(Drag::Zoom {
                index,
                origin,
                start,
                end,
                edge,
            }) => {
                let delta = (x - origin) as f64 / width.max(1.0) as f64 * duration;
                if (x - origin).abs() >= 2.0 {
                    match edge {
                        Edge::Left => self.model.set_zoom_range(index, start + delta, end),
                        Edge::Right => self.model.set_zoom_range(index, start, end + delta),
                        Edge::Body => self.model.move_zoom_clip(index, start + delta),
                    }
                }
                self.seek_edit(at);
            }
            None => {}
        }
        if phase == Phase::Up {
            self.drag = None;
        }
    }
}

/// Where a click places the copied zoom: on the playhead when close to it.
fn paste_time(m: &VideoEditState, x: f32, width: f32) -> f64 {
    let duration = m.composition_duration();
    let at = seconds(x, width, duration);
    if (at - m.playhead_seconds).abs() <= 8.0 / f64::from(width.max(1.0)) * duration {
        m.playhead_seconds
    } else {
        at
    }
}

fn edit_index(m: &VideoEditState, at: f64) -> usize {
    m.segment_order
        .iter()
        .rev()
        .copied()
        .find(|&i| m.segments_kept[i] && m.segment_start(i) <= at)
        .unwrap_or(0)
}

fn controls(c: &Clip, t: &Theme) -> El {
    let step = |key, name, path, by: f64| {
        button(key, name, t)
            .child(icons::icon(path, 17.0, t.text_secondary))
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    if c.trimming {
                        c.select_source(c.source_time + by)
                    } else {
                        c.seek_edit(c.model.playhead_seconds + by)
                    }
                }
            })
    };
    let (name, path) = if c.playing.is_some() {
        ("Pause", Icon::Pause)
    } else {
        ("Play", Icon::Play)
    };
    row()
        .w_full()
        .h(RULER)
        .px(10.0)
        .gap(4.0)
        .items_center()
        .child(step("back", "Back 1s", Icon::SkipBack, -1.0))
        .child(
            button("play", name, t)
                .child(icons::icon(path, 18.0, t.text))
                .on_press(|s: &mut Editor, tx: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.toggle(tx)
                    }
                }),
        )
        .child(step("next", "Forward 1s", Icon::SkipForward, 1.0))
        .child(
            button(
                "trim-mode",
                if c.trimming {
                    "Finish trimming"
                } else {
                    "Trim recording"
                },
                t,
            )
            .w(64.)
            .child(
                row()
                    .items_center()
                    .gap(4.)
                    .child(icons::icon(
                        Icon::Trim,
                        16.,
                        if c.trimming { t.text } else { t.text_secondary },
                    ))
                    .child(label(
                        if c.trimming { "Done" } else { "Trim" },
                        12.,
                        500.,
                        t.text,
                    )),
            )
            .on_press(|s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.toggle_trim()
                }
            }),
        )
        .child(el().grow(1.))
        .child(label(
            &clock(if c.trimming {
                c.source_time
            } else {
                c.model.playhead_seconds
            }),
            12.0,
            500.0,
            t.text,
        ))
}

/// Rune's native thumbnail batch has no Linux decoder. Sample through the
/// recording editor's FFmpeg command, without clearing another window's cache.
pub(super) struct Filmstrip {
    frames: Vec<(f64, rune::Pixels)>,
    pending: std::sync::mpsc::Receiver<(f64, rune::Pixels)>,
}

impl Filmstrip {
    pub(super) fn new(path: std::path::PathBuf, duration: f64, wake: rune::Waker) -> Self {
        let (send, pending) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let count = super::ffmpeg::thumbnail_count(duration);
            for i in 0..count {
                let time = super::ffmpeg::thumbnail_timestamp(duration, i, count);
                let Ok(out) = super::ffmpeg::ffmpeg_command()
                    .args([
                        "-v",
                        "error",
                        "-nostdin",
                        "-ss",
                        &format!("{time:.3}"),
                        "-i",
                    ])
                    .arg(&path)
                    .args([
                        "-an",
                        "-frames:v",
                        "1",
                        "-vf",
                        "scale=160:100:force_original_aspect_ratio=decrease",
                        "-c:v",
                        "png",
                        "-f",
                        "image2pipe",
                        "pipe:1",
                    ])
                    .output()
                else {
                    break;
                };
                let Ok(frame) = image::load_from_memory(&out.stdout) else {
                    continue;
                };
                let pixels = frame.into_rgba8();
                if send
                    .send((
                        time,
                        rune::Pixels::from_rgba(pixels.width(), pixels.height(), pixels.into_raw()),
                    ))
                    .is_err()
                {
                    break;
                }
                wake();
            }
        });
        Self {
            frames: Vec::new(),
            pending,
        }
    }
    pub(super) fn poll(&mut self) -> bool {
        let before = self.frames.len();
        self.frames.extend(self.pending.try_iter());
        before != self.frames.len()
    }
}

fn film(c: &Clip, width: f32, start: f64, end: f64) -> El {
    let mut strip = el()
        .absolute(0., 0.)
        .size(width, CLIP)
        .fill(Color::srgb(0x193c53))
        .inert();
    let count = (width / 78.).ceil().max(1.) as usize;
    let tile = width / count as f32;
    for i in 0..count {
        let at = start + (end - start) * (i as f64 + 0.5) / count as f64;
        if let Some((_, pixels)) = c
            .strip
            .frames
            .iter()
            .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()))
        {
            strip = strip.child(
                el().absolute(i as f32 * tile, 0.)
                    .size(tile + 0.5, CLIP)
                    .pixels_fit(pixels, SurfaceFit::Fill),
            );
        }
    }
    strip
}

/// Loudness columns standing on the lane's floor, under its name.
fn columns(width: u32, rgb: [u8; 3], level: impl Fn(u32) -> f32) -> rune::Pixels {
    let height = CLIP as u32;
    let mut image = image::RgbaImage::new(width, height);
    for x in 0..width {
        let bar = ((CLIP - 17.0) * level(x)).round().max(1.0) as u32;
        for y in height.saturating_sub(bar)..height {
            image.put_pixel(x, y, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        }
    }
    rune::Pixels::from_rgba(width, height, image.into_raw())
}

// Rasterize once per width, not once per playback frame. Reading the peak
// buckets for every column otherwise rescans the entire recording each tick.
pub(super) fn draw_peaks(
    peaks: &super::sound_peaks::Peaks,
    duration: f64,
    width: u32,
) -> rune::Pixels {
    let span = duration / f64::from(width);
    columns(width, [0x1f, 0xa8, 0x70], |x| {
        peaks.level(f64::from(x) * span, f64::from(x + 1) * span)
    })
}

/// The music as the composition hears it: looped until the edit ends.
pub(super) fn draw_music(
    peaks: &super::sound_peaks::Peaks,
    duration: f64,
    width: u32,
) -> rune::Pixels {
    let span = duration / f64::from(width);
    let length = peaks.seconds().max(0.02);
    columns(width, [0x8b, 0x6c, 0xf0], |x| {
        let start = (f64::from(x) * span) % length;
        peaks.level(start, start + span)
    })
}

/// A sound clip: its name over its waveform.
fn sound_block(
    left: f32,
    y: f32,
    width: f32,
    name: &str,
    hue: u32,
    wave: Option<El>,
    t: &Theme,
) -> El {
    let width = (width - 1.0).max(1.0);
    let tone = wash(hue, t);
    let mut body = el()
        .absolute(left, y)
        .size(width, CLIP)
        .clip_rounded(4.0)
        .fill(tone.fill)
        .inert()
        .children(wave);
    if width > 40.0 {
        body = body.child(row().absolute(8.0, 2.0).child(label(
            name,
            11.0,
            600.0,
            tone.ink.alpha(0.92),
        )));
    }
    body
}

#[allow(clippy::too_many_arguments)]
fn waveform(c: &Clip, left: f32, y: f32, width: f32, a: f64, b: f64, muted: bool, t: &Theme) -> El {
    let wave = c.waveform.as_ref().map(|pixels| {
        let scale = width / (b - a).max(0.001) as f32;
        el().absolute(-(a as f32) * scale, 0.)
            .size(c.model.metadata.duration_seconds as f32 * scale, CLIP)
            .pixels_fit(pixels, SurfaceFit::Stretch)
    });
    sound_block(left, y, width, "Recording audio", SOUND_GREEN, wave, t).opacity(
        if muted || c.model.audio_mode == AudioMode::Muted {
            0.35
        } else {
            1.
        },
    )
}

fn music_lane(c: &Clip, y: f32, width: f32, t: &Theme) -> Option<El> {
    let music = c.music.as_ref()?;
    let name = c.model.sound.background_file.as_ref()?.file_name()?;
    let wave = music.waveform.as_ref().map(|(_, pixels)| {
        el().absolute(0., 0.)
            .size(width, CLIP)
            .pixels_fit(pixels, SurfaceFit::Stretch)
    });
    let block = sound_block(
        0.,
        y,
        width + 1.,
        &name.to_string_lossy(),
        MUSIC_PURPLE,
        wave,
        t,
    );
    Some(block.opacity(if c.model.sound.mute_background {
        0.35
    } else {
        1.
    }))
}

/// Stretches of masked footage; drag either end to trim them.
fn redact_lane(mut tracks: El, c: &Clip, top: f32, scale: f32, t: &Theme) -> El {
    let picked = c.model.redact.selected_group;
    for group in super::redact::groups(&c.model) {
        let (mut start, mut end) = (group.start, group.end);
        if let Some(Drag::Redact {
            start: held,
            left,
            to,
            ..
        }) = c.drag
        {
            if (held - group.start).abs() < 1e-6 {
                if left {
                    start = to.clamp(0.0, end);
                } else {
                    end = to.max(start);
                }
            }
        }
        let width = ((end - start) as f32 * scale - 1.0).max(3.0);
        let color = super::redact::kind_color(group.majority_kind());
        let tone = tone(color, t);
        let mut block = el()
            .absolute(start as f32 * scale, top)
            .size(width, CLIP)
            .fill(tone.fill)
            .clip_rounded(4.0)
            .opacity(c.settle.map_or(1.0, |settle| settle.opacity()))
            .inert();
        if width > 32.0 {
            block = block.child(row().h_full().px(9.0).items_center().child(label(
                &redaction_group_kind_phrase(&group),
                12.0,
                600.0,
                tone.ink,
            )));
        }
        if picked.is_some_and(|(at, _)| at >= group.start - 1e-6 && at < group.end) {
            block = block.children(selection(width, color, true, t));
        }
        tracks = tracks.child(block);
    }
    tracks
}

/// A camera zoom, resized by the grips it shows once selected.
fn zoom_block(left: f32, width: f32, title: &str, selected: bool, hidden: bool, t: &Theme) -> El {
    let size = (width - 1.0).max(1.0);
    let tone = tone(CLIP_BLUE, t);
    let mut clip = el()
        .absolute(left, CAMERA)
        .size(size, CLIP)
        .fill(if hidden {
            tone.fill.alpha(0.18)
        } else {
            tone.fill
        })
        .clip_rounded(4.0)
        .inert();
    if hidden {
        clip = clip.radius(4.0).border(1.0, tone.edge.alpha(0.6));
    }
    if width > 32.0 {
        clip = clip.child(row().h_full().px(9.0).items_center().child(label(
            title,
            12.0,
            600.0,
            if hidden { t.text_muted } else { tone.ink },
        )));
    }
    if selected {
        clip = clip.children(selection(size, CLIP_BLUE, true, t));
    }
    clip
}

/// Tick spacing follows what is on screen, and only that part is drawn.
fn ruler(duration: f64, view: View, width: f32, t: &Theme) -> El {
    let duration = duration.max(0.001);
    let content = view.content;
    if content <= width {
        return super::transport::ruler(duration, width, t);
    }
    let visible = duration * f64::from(width / content);
    let major = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0]
        .into_iter()
        .find(|step| visible / step <= 14.0)
        .unwrap_or_else(|| (visible / 600.0).ceil() * 60.0);
    let mut ruler = el().key("timeline-ruler").w_full().h(RULER);
    let minor = major / 5.0;
    let from = duration * f64::from(view.offset / content);
    // One labelled step early, for a label that starts off screen.
    let first = ((from / major).floor() as usize).saturating_sub(1) * 5;
    let last = (((from + visible).min(duration)) / minor + 1e-6) as usize;
    for step in first..=last {
        let at = step as f64 * minor;
        let x = ((at / duration) as f32 * content).min(content - 1.0);
        let strong = step % 5 == 0;
        let height = if strong { 11.0 } else { 5.0 };
        ruler = ruler.child(
            el().absolute(x, RULER - height)
                .size(1.0, height)
                .fill(t.text.alpha(if strong { 0.22 } else { 0.12 })),
        );
        if strong && x + 48.0 < content {
            let seconds = at.round() as u64;
            ruler = ruler.child(row().absolute(x + 6.0, 13.0).child(label(
                &format!("{:02}:{:02}", seconds / 60, seconds % 60),
                12.0,
                500.0,
                t.text_secondary,
            )));
        }
    }
    ruler
}

fn scrollbar(view: View, width: f32, top: f32, t: &Theme) -> El {
    let thumb = (width / view.content * width).max(24.0);
    let room = (width - thumb).max(1.0);
    let at = view.offset / (view.content - width).max(1.0) * room;
    el().key("timeline-scrollbar")
        .label(crate::i18n::t("Scroll the timeline"))
        .absolute(0.0, top)
        .size(width, FOOT)
        .cursor(Cursor::Pointer)
        .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
            let width = s.width;
            if let Some(c) = &mut s.clip {
                let content = width * c.timeline_factor();
                let along = ((d.x - thumb / 2.0) / room).clamp(0.0, 1.0);
                c.scroll_timeline(along * (content - width), width);
            }
        })
        .child(
            el().absolute(at, (FOOT - 6.0) / 2.0)
                .size(thumb, 6.0)
                .radius(3.0)
                .fill(t.text.alpha(0.28))
                .inert(),
        )
}

/// The zoom slider over the timeline.
pub(super) fn zoom_control(c: &Clip, t: &Theme) -> El {
    let scale = c.model.timeline_scale.clamp(0.0, 100.0);
    row()
        .w(110.0)
        .gap(6.0)
        .items_center()
        .child(icons::icon(Icon::Zoom, 14.0, t.text_muted))
        .child(row().grow(1.0).min_w(0.0).child(value_field(
            "timeline-zoom",
            "Timeline zoom",
            scale as f32,
            0.0,
            100.0,
            format!("{:.1}×", factor(scale)),
            t,
            true,
            |s: &mut Editor, v, _| {
                if let Some(c) = &mut s.clip {
                    c.zoom_timeline(f64::from(v));
                }
            },
        )))
}

fn composition(mut tracks: El, c: &Clip, width: f32, t: &Theme) -> El {
    let m = &c.model;
    let scale = width / m.composition_duration() as f32;
    let mut insertion = None;
    for (i, start, a, b) in m.placed_segment_slots() {
        let x = start as f32 * scale;
        let speed = m.segment_speed(i);
        let w = ((b - a) / speed) as f32 * scale;
        let mut name = format!("Clip {}", i + 1);
        if speed != 1.0 {
            name.push_str(&format!("  {speed}×"));
        }
        if m.segment_is_muted(i) {
            name.push_str("  ·  Muted");
        }
        let selected = m.selected_segment == Some(i);
        let mut video = el()
            .absolute(x, EDIT)
            .size((w - 1.).max(1.), CLIP)
            .clip_rounded(4.)
            .inert()
            .child(film(c, w, a, b));
        if w > 46. {
            video = video.child(
                row()
                    .absolute(5., 5.)
                    .px(6.)
                    .h(20.)
                    .radius(4.)
                    .items_center()
                    .fill(if t.is_light() {
                        Color::WHITE.alpha(0.9)
                    } else {
                        Color::srgb(0).alpha(0.68)
                    })
                    .child(label(
                        &name,
                        11.,
                        500.,
                        if t.is_light() { t.text } else { Color::WHITE },
                    )),
            );
        }
        if selected {
            let size = (w - 1.).max(1.);
            if size > 24.0 {
                // Keeps the white grips legible over bright footage.
                for at in [0.0, size - 8.0] {
                    video = video.child(
                        el().absolute(at, 0.)
                            .size(8., CLIP)
                            .fill(Color::srgb(0).alpha(0.55)),
                    );
                }
            }
            video = video.children(selection(size, CLIP_BLUE, true, t));
        }
        tracks = tracks.child(video);
        let top = lanes(c).sound;
        let muted = m.segment_is_muted(i);
        if m.metadata.has_audio {
            tracks = tracks.child(waveform(c, x, top, w, a, b, muted, t));
        } else if i == 0 {
            tracks = tracks.child(sound_block(
                0.0,
                top,
                width + 1.0,
                "No recording audio  ·  click to add music",
                SILENT_SLATE,
                None,
                t,
            ));
        }
        if c.audio == Some(super::audio::Pick::Voice(i)) && m.metadata.has_audio {
            let size = (w - 1.).max(1.);
            tracks = tracks.child(
                el().absolute(x, top)
                    .size(size, CLIP)
                    .inert()
                    .children(selection(size, SOUND_GREEN, false, t)),
            );
        }
        if let Some(Drag::Arrange { index, target, .. }) = c.drag {
            if target == i && index != i {
                insertion = Some(if m.segment_start(index) < start {
                    x + w
                } else {
                    x
                });
            }
        }
    }
    if let Some(x) = insertion {
        tracks = tracks.child(
            el().absolute(x - 1.5, EDIT)
                .size(3.0, CLIP)
                .fill(t.text)
                .inert(),
        );
    }
    for (i, z) in m.zoom_clips.iter().enumerate() {
        let width = (z.end - z.start) as f32 * scale;
        let title = match z.mode {
            _ if width <= 92.0 => format!("{:.2}×", z.scale),
            ZoomMode::Auto => format!("Auto  {:.2}×", z.scale),
            ZoomMode::Manual => format!("Manual  {:.2}×", z.scale),
        };
        tracks = tracks.child(zoom_block(
            z.start as f32 * scale,
            width,
            &title,
            m.selected_zoom == Some(i),
            z.hidden,
            t,
        ));
    }
    if let (Some(hover), Some(length)) = (c.paste_hover, m.clipboard_duration_for()) {
        let at = paste_time(m, hover, width);
        if m.paste_spot_is_free(at, length) {
            let tone = wash(CLIP_BLUE, t);
            tracks = tracks.child(
                row()
                    .absolute(at as f32 * scale, CAMERA)
                    .size((length as f32 * scale - 1.0).max(3.0), CLIP)
                    .radius(4.0)
                    .center()
                    .fill(tone.fill.alpha(0.55))
                    .border(1.0, tone.edge.alpha(0.8))
                    .inert()
                    .child(label("Paste", 12.0, 600.0, tone.ink)),
            );
        }
    }
    let below = lanes(c);
    if let Some(top) = below.webcam {
        tracks = super::webcam_ui::lane(tracks, c, top, scale, t);
    }
    if let Some(top) = below.redact {
        tracks = match c.live_scan() {
            Some((live, targets)) => tracks.child(super::scanlane::lane(
                c, live, targets, top, scale, width, t,
            )),
            None => redact_lane(tracks, c, top, scale, t),
        };
    }
    if let Some(top) = below.music {
        if let Some(lane) = music_lane(c, top, width, t) {
            tracks = tracks.child(lane);
        }
        if c.audio == Some(super::audio::Pick::Music) {
            tracks = tracks.child(
                el().absolute(0.0, top)
                    .size(width, CLIP)
                    .inert()
                    .children(selection(width, MUSIC_PURPLE, false, t)),
            );
        }
    }
    let x = m.playhead_seconds as f32 * scale;
    playhead(tracks, x.clamp(1., width.max(2.) - 1.), below.end)
}

pub(super) fn dock(s: &Editor, c: &Clip, t: &Theme) -> El {
    let meta = &c.model.metadata;
    let duration = meta.duration_seconds;
    let trimmed = if meta.has_audio { 2.0 } else { 1.0 } * ROW;
    let below = lanes(c);
    let height = if c.trimming {
        EDIT + trimmed
    } else {
        below.end
    } + FOOT;
    let name = |title: &str| {
        row()
            .w_full()
            .h(ROW)
            .px(16.0)
            .items_center()
            .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
            .child(label(title, 12.0, 500.0, t.text_secondary))
    };
    let mut names = col()
        .w(GUTTER)
        .h(height)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.border)
        .child(controls(c, t));
    if c.trimming {
        let edge = |key, title, start| {
            text_button(key, title, t, false).on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.trim(start, c.source_time);
                }
            })
        };
        names = names.child(
            row()
                .w_full()
                .h(ROW)
                .px(10.)
                .gap(5.)
                .items_center()
                .child(edge("trim-in", "Set start", true))
                .child(edge("trim-out", "Set end", false))
                .child(
                    super::widgets::plain_icon_button(
                        "reset-trim",
                        super::image_editor::icons::Icon::Reset,
                        "Restore full recording",
                        t,
                    )
                    .on_press(|s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.set_trim_start(0.);
                            c.model.set_trim_end(c.model.metadata.duration_seconds);
                            sequence::pack(&mut c.model);
                            c.seek(c.source_time);
                        }
                    }),
                ),
        );
    } else {
        names = names
            .child(name("Video").justify_between().child(
                text_button("split", "Split  ·  S", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.split()
                        }
                    },
                ),
            ))
            .child(
                name("Camera").justify_between().child(
                    text_button(
                        "add-zoom",
                        if c.model.add_zoom_tool {
                            "Cancel"
                        } else {
                            "+ Zoom"
                        },
                        t,
                        c.model.add_zoom_tool,
                    )
                    .on_press(|s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.pause();
                            c.model.set_add_zoom_tool(!c.model.add_zoom_tool);
                        }
                    }),
                ),
            );
    }
    if !c.trimming && below.webcam.is_some() {
        names = names.child(name("Webcam"));
    }
    if !c.trimming && below.redact.is_some() {
        let title = c.live_scan().map_or_else(
            || "Redact".to_owned(),
            |(live, _)| format!("Redact  ·  scanning {}%", live.percent()),
        );
        names = names.child(name(&title));
    }
    if !c.trimming || meta.has_audio {
        names = names.child(name(if c.model.audio_mode == AudioMode::Muted {
            "Sound · muted"
        } else {
            "Sound"
        }));
    }
    if !c.trimming && below.music.is_some() {
        names = names.child(name("Music"));
    }
    let visible = s.width;
    // Everything on the tracks is laid out across the whole timeline, then
    // scrolled.
    let view = c.timeline_view(visible);
    let width = view.content;
    let x = |time: f64| (time / duration) as f32 * width;
    let start = x(c.model.trim_start_seconds);
    let end = x(c.model.trim_end_seconds);
    let mut tracks = el()
        .key("tracks")
        .w(0.0)
        .grow(1.0)
        .h(height)
        .clip_rounded(0.0)
        .fill(t.bg)
        .on_layout_tx(|s: &mut Editor, r, tx: &mut Tx| {
            if (s.width - r[2]).abs() > 0.5 {
                s.width = r[2];
                s.resized = true;
                tx.request_poll();
            }
        })
        .on_drag(|s: &mut Editor, d, _: &mut Tx| {
            if let Some(c) = &mut s.clip {
                // Held for the whole drag, so the pointer keeps its place even
                // as the edit's length changes under it.
                if d.phase == Phase::Down {
                    c.pan = c.timeline_view(d.w).offset;
                }
                c.drag_at(d.phase, d.x + c.pan, d.y, d.w * c.timeline_factor());
            }
        })
        .on_wheel(|s: &mut Editor, ev: WheelEvent, _: &mut Tx| {
            let width = s.width;
            let Some(c) = s.clip.as_mut().filter(|c| c.model.timeline_scale > 0.0) else {
                return false;
            };
            let delta = if ev.dx.abs() > ev.dy.abs() {
                ev.dx
            } else {
                ev.dy
            };
            c.scroll_timeline(c.timeline_view(width).offset - delta, width);
            true
        })
        .on_secondary_press_local(|s: &mut Editor, p, _: &mut Tx| {
            s.open_context(p.x, p.y, p.window());
        })
        .on_pointer_move_local(|s: &mut Editor, p, tx: &mut Tx| {
            let hover = s
                .clip
                .as_mut()
                .filter(|c| c.model.is_pasting_clip() && p.y >= CAMERA && p.y < CAMERA + ROW);
            match hover {
                Some(c) => c.paste_hover = Some(p.x + c.timeline_view(p.w).offset),
                None => {
                    if s.clip.as_mut().and_then(|c| c.paste_hover.take()).is_none() {
                        tx.live_only();
                    }
                }
            }
        })
        .on_hover_change(|s: &mut Editor, over, _: &mut Tx| {
            if let Some(c) = s.clip.as_mut().filter(|_| !over) {
                c.paste_hover = None;
            }
        });
    if visible > 0.0 {
        let mut timeline = el()
            .key("timeline-content")
            .absolute(-view.offset, 0.0)
            .size(width, height);
        if !c.trimming {
            let length = c.model.composition_duration();
            timeline = timeline.child(ruler(length, view, visible, t).inert());
            timeline = composition(timeline, c, width, t);
        } else {
            timeline = timeline
                .child(ruler(duration, view, visible, t).inert())
                .child(
                    el().absolute(0., EDIT)
                        .size(width, CLIP)
                        .clip_rounded(6.)
                        .inert()
                        .child(film(c, width, 0., duration)),
                );
            if meta.has_audio {
                timeline =
                    timeline.child(waveform(c, 0., EDIT + ROW, width, 0., duration, false, t));
            }
            for (i, (a, b)) in c.model.segment_boundaries().into_iter().enumerate() {
                let left = x(a);
                let w = x(b) - left;
                if !c.model.segments_kept[i] {
                    timeline = timeline.child(
                        el().absolute(left, EDIT)
                            .size(w, trimmed)
                            .fill(t.bg.alpha(0.87))
                            .inert(),
                    );
                } else if c.model.segment_is_muted(i) && meta.has_audio {
                    timeline = timeline.child(
                        el().absolute(left, EDIT + ROW)
                            .size(w, CLIP)
                            .fill(t.bg.alpha(0.7))
                            .inert(),
                    );
                }
                if i > 0 {
                    timeline = timeline.child(
                        el().absolute(left - 1.0, EDIT)
                            .size(2.0, trimmed)
                            .fill(t.bg)
                            .inert(),
                    );
                }
                if c.model.selected_segment == Some(i) {
                    timeline = timeline.child(
                        el().absolute(left, EDIT)
                            .size(w, trimmed)
                            .radius(4.0)
                            .border(1.5, tone(CLIP_BLUE, t).edge)
                            .inert(),
                    );
                }
            }
            for (left, w) in [(0.0, start), (end, width - end)] {
                timeline = timeline.child(
                    el().absolute(left, EDIT)
                        .size(w, trimmed)
                        .fill(t.bg.alpha(0.8))
                        .inert(),
                );
            }
            // The kept range wears the selected look, with grips at both ends.
            timeline = timeline.child(
                el().absolute(start, EDIT)
                    .size((end - start).max(1.0), trimmed)
                    .radius(4.0)
                    .border(1.5, tone(CLIP_BLUE, t).edge)
                    .inert(),
            );
            for edge in [start + 2.0, (end - 6.0).max(start)] {
                timeline = timeline.child(
                    el().absolute(edge, EDIT + 8.0)
                        .size(4.0, trimmed - 16.0)
                        .radius(2.0)
                        .fill(if t.is_light() {
                            tone(CLIP_BLUE, t).edge
                        } else {
                            tone(CLIP_BLUE, t).ink
                        })
                        .inert(),
                );
            }
            timeline = timeline.child(
                el().absolute(x(c.source_time).min(width - 2.0), EDIT)
                    .size(2.0, trimmed)
                    .fill(t.text_secondary)
                    .inert(),
            );
        }
        tracks = tracks.child(timeline);
        if width > visible {
            tracks = tracks.child(scrollbar(view, visible, height - FOOT, t));
        }
    }
    row()
        .key("video-timeline")
        .w_full()
        .h(height)
        .fill(t.panel)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(names)
        .child(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filmstrip_decodes_recording_frames_without_a_native_player() {
        let path = std::env::temp_dir().join(format!(
            "apexshot-filmstrip-{}-{}.mp4",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let out = super::super::ffmpeg::ffmpeg_command()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=1",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let strip = Filmstrip::new(path.clone(), 1., std::sync::Arc::new(|| {}));
        let frames: Vec<_> = strip.pending.into_iter().collect();
        std::fs::remove_file(path).unwrap();
        assert!(frames.len() >= 2);
        assert_eq!(frames[0].1.size(), (160, 90));
        assert!(frames.last().unwrap().0 > 0.8);
    }

    #[test]
    fn dragging_a_grip_trims_outer_ends_and_rolls_inner_cuts() {
        let model = VideoEditState::new(crate::recording::editor::VideoMetadata {
            path: "rune-grip-test.mp4".into(),
            width: 1280,
            height: 720,
            duration_seconds: 10.0,
            frame_rate: 30.0,
            file_size_bytes: 0,
            has_audio: false,
        });
        let mut c = Clip::new(model, std::sync::Arc::new(|| {}));
        c.model.add_cut(4.0);
        sequence::pack(&mut c.model);
        c.resize(0, true, 1.0);
        c.resize(1, false, 8.0);
        c.resize(0, false, 5.0);
        assert_eq!(c.model.trim_start_seconds, 1.0);
        assert_eq!(c.model.trim_end_seconds, 8.0);
        assert_eq!(c.model.cuts, vec![5.0]);
        assert!(!c.model.has_segment_gaps());
        c.resize(1, false, 14.0);
        assert_eq!(c.model.trim_end_seconds, 10.0);
        assert_eq!(c.model.freeze_tail_seconds(), 0.0);
        assert!(super::super::session::supported(&c.model.to_project()));
    }

    #[test]
    fn nearest_handle_wins_even_on_a_short_trim() {
        assert_eq!(hit(19.0, 12.0, 20.0), Drag::End);
        assert_eq!(hit(13.0, 12.0, 20.0), Drag::Start);
        assert_eq!(hit(50.0, 12.0, 80.0), Drag::Scrub);
    }

    #[test]
    fn dragging_past_the_ruler_cannot_add_a_frozen_tail() {
        assert_eq!(seconds(-20.0, 100.0, 8.0), 0.0);
        assert_eq!(seconds(25.0, 100.0, 8.0), 2.0);
        assert_eq!(seconds(120.0, 100.0, 8.0), 8.0);
    }
}
