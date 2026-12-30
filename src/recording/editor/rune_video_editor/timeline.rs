use super::{theme::Theme, transport::*, widgets::label, AudioMode, Clip, Editor};
use rune::{col, el, row, Color, El, Phase, SurfaceFit, Tx};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drag {
    Start,
    End,
    Scrub,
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
            self.seek(self.model.trim_start_seconds);
        } else {
            self.model.set_trim_end(at);
            self.seek(self.model.trim_end_seconds);
        }
    }
}

fn controls(c: &Clip, t: &Theme) -> El {
    let step = |key, name, path, by: f64| {
        button(key, name, t)
            .child(filled(path, 17.0, t.text_secondary))
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.seek(c.source_time + by)
                }
            })
    };
    let (name, path) = if c.player.is_playing() {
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
        .child(label(&clock(c.source_time), 13.0, 500.0, t.text))
}

fn film(c: &Clip, width: f32) -> El {
    let mut strip = el()
        .absolute(0.0, RULER)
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
        .absolute(0.0, RULER + ROW)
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

pub(super) fn dock(s: &Editor, c: &Clip, t: &Theme) -> El {
    let meta = &c.model.metadata;
    let duration = meta.duration_seconds;
    let lanes = if meta.has_audio { 2.0 } else { 1.0 } * ROW;
    let height = RULER + lanes + FOOT;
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
        .child(name("Recording"));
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
        .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
            let Some(c) = &mut s.clip else { return };
            if d.phase == Phase::Down {
                c.drag = Some(if d.y < RULER {
                    Drag::Scrub
                } else {
                    hit(d.x, start, end)
                });
            }
            let at = seconds(d.x, d.w, duration);
            match c.drag {
                Some(Drag::Start) => c.trim(true, at),
                Some(Drag::End) => c.trim(false, at),
                Some(Drag::Scrub) => c.seek(at),
                None => {}
            }
            if d.phase == Phase::Up {
                c.drag = None;
            }
        });
    if width > 0.0 {
        tracks = tracks
            .child(ruler(duration, width, t).inert())
            .child(film(c, width));
        if meta.has_audio {
            tracks = tracks.child(waveform(c, width));
        }
        for (left, w) in [(0.0, start), (end, width - end)] {
            tracks = tracks.child(
                el().absolute(left, RULER)
                    .size(w, lanes)
                    .fill(t.bg.alpha(0.8))
                    .inert(),
            );
        }
        for edge in [start, (end - 6.0).max(start)] {
            tracks = tracks.child(
                el().absolute(edge, RULER)
                    .size(6.0, lanes)
                    .radius(3.0)
                    .fill(t.accent)
                    .inert(),
            );
        }
        tracks = playhead(
            tracks,
            x(c.source_time).clamp(1.0, width.max(2.0) - 1.0),
            height,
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
