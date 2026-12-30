use super::{
    sequence,
    theme::Theme,
    transport::*,
    widgets::{label, text_button},
    AudioMode, Clip, Editor, VideoEditState,
};
const EDIT: f32 = RULER;
const CAMERA: f32 = EDIT + ROW;
const SOURCE: f32 = CAMERA + ROW;
use rune::{col, el, row, Color, El, Phase, SurfaceFit, Tx};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drag {
    Start,
    End,
    Scrub,
    SeekEdit,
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

impl Clip {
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

    fn begin_drag(&mut self, x: f32, y: f32, width: f32) -> Drag {
        self.pause();
        let m = &mut self.model;
        let duration = m.composition_duration();
        let at = seconds(x, width, duration);
        if y >= SOURCE + ROW && m.metadata.has_audio {
            self.tool = super::view::Tool::Audio;
            return Drag::Scrub;
        }
        if y >= SOURCE {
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
            Some(Drag::SeekEdit) => self.seek_edit(at),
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
            .child(filled(path, 17.0, t.text_secondary))
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.seek_edit(c.model.playhead_seconds + by)
                }
            })
    };
    let (name, path) = if c.playing.is_some() {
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
        .child(step("back", "Back 1s", "M5 5h3v14H5zM20 5v14l-10-7z", -1.0))
        .child(
            button("play", name, t)
                .child(filled(path, 18.0, t.text))
                .on_press(|s: &mut Editor, tx: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.toggle(tx)
                    }
                }),
        )
        .child(step(
            "next",
            "Forward 1s",
            "M16 5h3v14h-3zM4 5v14l10-7z",
            1.0,
        ))
        .child(label(&clock(c.model.playhead_seconds), 13.0, 500.0, t.text))
}

fn film(c: &Clip, width: f32) -> El {
    let mut strip = el()
        .absolute(0.0, SOURCE)
        .size(width, CLIP)
        .clip_rounded(6.0)
        .fill(Color::srgb(0x23272e))
        .inert();
    let count = (width / 80.0).ceil().max(1.0) as usize;
    let tile = width / count as f32;
    for i in 0..count {
        let index = (2 * i + 1) * c.strip.len() / (2 * count);
        if let Some(frame) = c.strip.frame(index).filter(|f| f.is_ready()) {
            strip = strip.child(
                el().absolute(i as f32 * tile, 0.0)
                    .size(tile, CLIP)
                    .pixels_fit(frame.pixels(), SurfaceFit::Fill)
                    .opacity(0.72),
            );
        }
    }
    strip
}

// Rasterize once per width, not once per playback frame. Reading the peak
// buckets for every column otherwise rescans the entire recording each tick.
pub(super) fn draw_peaks(
    peaks: &super::sound_peaks::Peaks,
    duration: f64,
    width: u32,
) -> rune::Pixels {
    let height = CLIP as u32;
    let mut image = image::RgbaImage::new(width, height);
    let columns = width.div_ceil(3);
    let span = duration / columns as f64;
    for i in 0..columns {
        let level = peaks.level(i as f64 * span, (i + 1) as f64 * span);
        let bar = ((CLIP - 6.0) * level).round().max(1.0) as u32;
        let top = (height - bar) / 2;
        for x in i * 3..(i * 3 + 2).min(width) {
            for y in top..top + bar {
                image.put_pixel(x, y, image::Rgba([0x69, 0xd7, 0xb9, 255]));
            }
        }
    }
    rune::Pixels::from_rgba(width, height, image.into_raw())
}

fn waveform(c: &Clip, width: f32) -> El {
    let mut lane = el()
        .absolute(0.0, SOURCE + ROW)
        .size(width, CLIP)
        .clip_rounded(6.0)
        .fill(Color::srgb(0x15443e))
        .inert();
    if let Some(pixels) = &c.waveform {
        lane = lane.pixels_fit(pixels, SurfaceFit::Stretch);
    }
    lane.opacity(if c.model.audio_mode == AudioMode::Muted {
        0.35
    } else {
        1.0
    })
}

fn block(left: f32, y: f32, width: f32, title: &str, fill: Color, selected: bool, t: &Theme) -> El {
    let mut clip = el()
        .absolute(left, y)
        .size((width - 1.0).max(1.0), CLIP)
        .fill(fill)
        .clip_rounded(6.0)
        .border(if selected { 2.0 } else { 0.0 }, t.accent)
        .inert();
    if width > 32.0 {
        clip = clip.child(row().h_full().px(9.0).items_center().child(label(
            title,
            12.0,
            500.0,
            Color::WHITE,
        )));
    }
    clip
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
        tracks = tracks.child(block(
            x,
            EDIT,
            w,
            &name,
            Color::srgb(0x3b414b),
            m.selected_segment == Some(i),
            t,
        ));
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
                .fill(t.accent)
                .inert(),
        );
    }
    for (i, z) in m.zoom_clips.iter().enumerate() {
        let x = z.start as f32 * scale;
        let w = (z.end - z.start) as f32 * scale;
        let name = format!("{:.2}×", z.scale);
        tracks = tracks.child(block(
            x,
            CAMERA,
            w,
            &name,
            Color::srgb(0x1d3f73),
            m.selected_zoom == Some(i),
            t,
        ));
    }
    let x = m.playhead_seconds as f32 * scale;
    playhead(tracks, x.clamp(1.0, width.max(2.0) - 1.0), SOURCE)
}

pub(super) fn dock(s: &Editor, c: &Clip, t: &Theme) -> El {
    let meta = &c.model.metadata;
    let duration = meta.duration_seconds;
    let lanes = if meta.has_audio { 2.0 } else { 1.0 } * ROW;
    let height = SOURCE + lanes + FOOT;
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
        .child(controls(c, t))
        .child(name("Edit").justify_between().child(
            text_button("split", "Split  ·  S", t, false).on_press(|s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.split()
                }
            }),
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
        )
        .child(name("Source").justify_between().child(label(
            &clock(c.source_time),
            12.0,
            500.0,
            t.text_muted,
        )));
    if meta.has_audio {
        names = names.child(name(if c.model.audio_mode == AudioMode::Muted {
            "Sound · muted"
        } else {
            "Sound"
        }));
    }
    let width = s.width;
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
                c.drag_at(d.phase, d.x, d.y, d.w);
            }
        });
    if width > 0.0 {
        tracks = tracks
            .child(ruler(c.model.composition_duration(), width, t).inert())
            .child(film(c, width));
        if meta.has_audio {
            tracks = tracks.child(waveform(c, width));
        }
        tracks = composition(tracks, c, width, t);
        for (i, (a, b)) in c.model.segment_boundaries().into_iter().enumerate() {
            let left = x(a);
            let w = x(b) - left;
            if !c.model.segments_kept[i] {
                tracks = tracks.child(
                    el().absolute(left, SOURCE)
                        .size(w, lanes)
                        .fill(t.bg.alpha(0.87))
                        .inert(),
                );
            } else if c.model.segment_is_muted(i) && meta.has_audio {
                tracks = tracks.child(
                    el().absolute(left, SOURCE + ROW)
                        .size(w, CLIP)
                        .fill(t.bg.alpha(0.7))
                        .inert(),
                );
            }
            if i > 0 {
                tracks = tracks.child(
                    el().absolute(left - 1.0, SOURCE)
                        .size(2.0, lanes)
                        .fill(t.bg)
                        .inert(),
                );
            }
            if c.model.selected_segment == Some(i) {
                tracks = tracks.child(
                    el().absolute(left, SOURCE)
                        .size(w, lanes)
                        .border(1.5, t.accent)
                        .inert(),
                );
            }
        }
        for (left, w) in [(0.0, start), (end, width - end)] {
            tracks = tracks.child(
                el().absolute(left, SOURCE)
                    .size(w, lanes)
                    .fill(t.bg.alpha(0.8))
                    .inert(),
            );
        }
        for edge in [start, (end - 6.0).max(start)] {
            tracks = tracks.child(
                el().absolute(edge, SOURCE)
                    .size(6.0, lanes)
                    .radius(3.0)
                    .fill(t.accent)
                    .inert(),
            );
        }
        tracks = tracks.child(
            el().absolute(x(c.source_time).min(width - 2.0), SOURCE)
                .size(2.0, lanes)
                .fill(t.accent)
                .inert(),
        );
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
