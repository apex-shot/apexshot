use super::{
    sequence,
    theme::Theme,
    transport::*,
    widgets::{label, text_button},
    AudioMode, Clip, Editor, VideoEditState,
};
const EDIT: f32 = RULER;
const CAMERA: f32 = EDIT + ROW;
const AUDIO: f32 = CAMERA + ROW;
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

    fn begin_drag(&mut self, x: f32, y: f32, width: f32) -> Drag {
        self.pause();
        let m = &mut self.model;
        let duration = m.composition_duration();
        let at = seconds(x, width, duration);
        if !self.trimming && y >= AUDIO && m.metadata.has_audio {
            self.tool = super::view::Tool::Audio;
            return Drag::SeekEdit;
        }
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
                    if c.trimming {
                        c.select_source(c.source_time + by)
                    } else {
                        c.seek_edit(c.model.playhead_seconds + by)
                    }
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
                    .child(filled(
                        "M3 4h6v2H5v12h4v2H3zM21 4h-6v2h4v12h-4v2h6zM11 2h2v20h-2z",
                        16.,
                        if c.trimming {
                            t.accent
                        } else {
                            t.text_secondary
                        },
                    ))
                    .child(label(
                        if c.trimming { "Done" } else { "Trim" },
                        12.,
                        500.,
                        if c.trimming { t.accent } else { t.text },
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

fn waveform(c: &Clip, left: f32, y: f32, width: f32, a: f64, b: f64, muted: bool) -> El {
    let mut lane = el()
        .absolute(left, y)
        .size(width, CLIP)
        .clip_rounded(5.)
        .fill(Color::srgb(0x15443e))
        .inert();
    if let Some(pixels) = &c.waveform {
        let scale = width / (b - a).max(0.001) as f32;
        lane = lane.child(
            el().absolute(-(a as f32) * scale, 0.)
                .size(c.model.metadata.duration_seconds as f32 * scale, CLIP)
                .pixels_fit(pixels, SurfaceFit::Stretch),
        );
    }
    lane.opacity(if muted || c.model.audio_mode == AudioMode::Muted {
        0.35
    } else {
        1.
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
        let selected = m.selected_segment == Some(i);
        let mut video = el()
            .absolute(x, EDIT)
            .size((w - 1.).max(1.), CLIP)
            .clip_rounded(6.)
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
                    .fill(Color::srgb(0).alpha(0.68))
                    .child(label(&name, 11., 500., Color::WHITE)),
            );
        }
        if selected {
            video = video.child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .radius(6.)
                    .border(2., t.accent),
            );
        }
        tracks = tracks.child(video);
        if m.metadata.has_audio {
            tracks = tracks.child(waveform(c, x, AUDIO, w, a, b, m.segment_is_muted(i)));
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
    playhead(
        tracks,
        x.clamp(1., width.max(2.) - 1.),
        if m.metadata.has_audio {
            AUDIO + ROW
        } else {
            AUDIO
        },
    )
}

pub(super) fn dock(s: &Editor, c: &Clip, t: &Theme) -> El {
    let meta = &c.model.metadata;
    let duration = meta.duration_seconds;
    let lanes = if meta.has_audio { 2.0 } else { 1.0 } * ROW;
    let height = if c.trimming { EDIT } else { CAMERA } + lanes + FOOT;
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
        if !c.trimming {
            tracks = tracks.child(ruler(c.model.composition_duration(), width, t).inert());
            tracks = composition(tracks, c, width, t);
        } else {
            tracks = tracks.child(ruler(duration, width, t).inert()).child(
                el().absolute(0., EDIT)
                    .size(width, CLIP)
                    .clip_rounded(6.)
                    .inert()
                    .child(film(c, width, 0., duration)),
            );
            if meta.has_audio {
                tracks = tracks.child(waveform(c, 0., EDIT + ROW, width, 0., duration, false));
            }
            for (i, (a, b)) in c.model.segment_boundaries().into_iter().enumerate() {
                let left = x(a);
                let w = x(b) - left;
                if !c.model.segments_kept[i] {
                    tracks = tracks.child(
                        el().absolute(left, EDIT)
                            .size(w, lanes)
                            .fill(t.bg.alpha(0.87))
                            .inert(),
                    );
                } else if c.model.segment_is_muted(i) && meta.has_audio {
                    tracks = tracks.child(
                        el().absolute(left, EDIT + ROW)
                            .size(w, CLIP)
                            .fill(t.bg.alpha(0.7))
                            .inert(),
                    );
                }
                if i > 0 {
                    tracks = tracks.child(
                        el().absolute(left - 1.0, EDIT)
                            .size(2.0, lanes)
                            .fill(t.bg)
                            .inert(),
                    );
                }
                if c.model.selected_segment == Some(i) {
                    tracks = tracks.child(
                        el().absolute(left, EDIT)
                            .size(w, lanes)
                            .border(1.5, t.accent)
                            .inert(),
                    );
                }
            }
            for (left, w) in [(0.0, start), (end, width - end)] {
                tracks = tracks.child(
                    el().absolute(left, EDIT)
                        .size(w, lanes)
                        .fill(t.bg.alpha(0.8))
                        .inert(),
                );
            }
            for edge in [start, (end - 6.0).max(start)] {
                tracks = tracks.child(
                    el().absolute(edge, EDIT)
                        .size(6.0, lanes)
                        .radius(3.0)
                        .fill(t.accent)
                        .inert(),
                );
            }
            tracks = tracks.child(
                el().absolute(x(c.source_time).min(width - 2.0), EDIT)
                    .size(2.0, lanes)
                    .fill(t.accent)
                    .inert(),
            );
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
