//! The mixer, the music track and preview playback of the composition's mix.
use super::{
    background,
    theme::Theme,
    view::{choices, percent},
    widgets as w, AudioMode, Clip, Editor,
};
use crate::recording::editor::{
    sound::{self, MicPreset, SoundPlan, CLICK_SOFT},
    sound_peaks::{self, Peaks},
};
use rune::{col, el, row, Color, Cursor, El, FileDialogOptions, Tx, Waker};
use std::{path::PathBuf, sync::mpsc};

/// Which sound clip on the timeline is selected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pick {
    Voice(usize),
    Music,
}

const MUSIC_TYPES: [&str; 7] = ["mp3", "wav", "m4a", "aac", "ogg", "flac", "opus"];

impl Clip {
    /// Selecting a sound clip opens its controls on the right.
    pub(super) fn pick_sound(&mut self, pick: Pick) {
        self.clear_picks();
        self.model.selected_segment = None;
        self.model.selected_zoom = None;
        self.audio = Some(pick);
    }

    /// The mix (voice mode, music, clicks, volume) is heard instead of the
    /// footage's own track whenever export would lay it over the video.
    pub(super) fn mixes_sound(&self) -> bool {
        self.model.sound.shapes_export() && self.sound.available()
    }

    pub(super) fn sync_mix(&mut self) {
        self.sync_audio();
        if !self.mixes_sound() {
            self.sound.stop();
            return;
        }
        let model = &self.model;
        self.sound.update(
            self.playing.is_some(),
            model.playhead_seconds,
            sound::change_key(model),
            || SoundPlan::from_state(model),
        );
    }

    fn set_click_sound(&mut self, on: bool) {
        self.model.sound.click_sound = on.then(|| CLICK_SOFT.to_owned());
    }

    /// Measure the chosen music once, for its timeline waveform and meter.
    pub(super) fn poll_music(&mut self, wake: Waker) -> bool {
        let chosen = self.model.sound.background_file.as_ref();
        let mut changed = false;
        if self.music.as_ref().map(|m| &m.path) != chosen {
            changed = true;
            self.music = chosen.map(|path| {
                let source = path.clone();
                Music {
                    path: path.clone(),
                    peaks: None,
                    measuring: Some(background(wake, move || {
                        sound_peaks::measure_peaks(&source)
                    })),
                    waveform: None,
                }
            });
        }
        let Some(music) = &mut self.music else {
            return changed;
        };
        if let Some(peaks) = music.measuring.as_ref().and_then(|rx| rx.try_recv().ok()) {
            music.measuring = None;
            music.peaks = peaks;
            changed = true;
        }
        changed
    }

    /// Voice, music and master levels at the playhead, 0..=1.
    fn levels(&self) -> [f32; 3] {
        if self.playing.is_none() {
            return [0.0; 3];
        }
        let model = &self.model;
        let at = |peaks: &Peaks, t: f64| peaks.level((t - 0.04).max(0.0), t + 0.01);
        let voice = match &self.peaks {
            Some(peaks) if !model.is_muted() && !model.muted_for_source(self.source_time) => {
                at(peaks, self.source_time)
            }
            _ => 0.0,
        };
        let music = match self.music.as_ref().and_then(|m| m.peaks.as_ref()) {
            Some(peaks) if model.sound.background_active() && peaks.seconds() > 0.0 => {
                at(peaks, model.playhead_seconds % peaks.seconds())
                    * model.sound.background_volume as f32
            }
            _ => 0.0,
        };
        let master = ((voice + music) * model.sound.volume as f32).min(1.0);
        [voice, music, master]
    }
}

/// The background music as the timeline and mixer see it.
pub(super) struct Music {
    path: PathBuf,
    pub peaks: Option<Peaks>,
    measuring: Option<mpsc::Receiver<Option<Peaks>>>,
    /// The looped waveform, keyed by the width and length it was drawn for.
    pub waveform: Option<((u32, u64), rune::Pixels)>,
}

/// The floor of the meters and faders.
const FLOOR_DB: f32 = -48.0;
/// Where the meters turn from green to amber.
const HOT_DB: f32 = -9.0;
const METER: f32 = 148.0;

fn position(level: f32) -> f32 {
    if level <= 0.0 {
        return 0.0;
    }
    (1.0 - 20.0 * level.log10() / FLOOR_DB).clamp(0.0, 1.0)
}

/// The volume a fader position stands for, in whole percent.
fn volume_at(position: f32) -> f64 {
    if position <= 0.02 {
        return 0.0;
    }
    let level = 10f32.powf((1.0 - position.min(1.0)) * FLOOR_DB / 20.0);
    f64::from((level * 100.0).round()) / 100.0
}

struct Channel {
    key: &'static str,
    name: &'static str,
    level: f32,
    /// The fader's volume and setter; the voice has no level of its own.
    fader: Option<(f64, fn(&mut Clip, f64))>,
    muted: bool,
    mute: Option<fn(&mut Clip)>,
}

fn strip(channel: Channel, t: &Theme) -> El {
    let ticks = |width: f32| {
        let mut marks = el().w(width).h(METER).inert();
        for step in 0..=16 {
            let major = step % 2 == 0;
            let length = if major { width } else { width * 0.5 };
            marks = marks.child(
                el().absolute(width - length, step as f32 / 16.0 * (METER - 1.0))
                    .size(length, 1.0)
                    .fill(t.text.alpha(if major { 0.28 } else { 0.14 })),
            );
        }
        marks
    };
    let fill = |from: f32, to: f32, color: u32| {
        el().absolute(1.0, (1.0 - to) * METER)
            .size(10.0, (to - from) * METER)
            .fill(Color::srgb(color))
    };
    let level = position(channel.level);
    let hot = position(10f32.powf(HOT_DB / 20.0));
    let mut meter = el()
        .key(format!("meter-{}", channel.key))
        .size(12.0, METER)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(t.text.alpha(0.07))
        .inert();
    if level > 0.0 {
        meter = meter.child(fill(0.0, level.min(hot), 0x34d058));
        if level > hot {
            meter = meter.child(fill(hot, level, 0xf2c23c));
        }
    }
    let mut scale = el().w(18.0).h(METER).inert();
    for db in [0, -6, -12, -24, -48] {
        let y = db as f32 / FLOOR_DB * METER;
        scale = scale.child(
            row()
                .absolute(0.0, (y - 6.0).clamp(0.0, METER - 12.0))
                .child(w::label(&db.to_string(), 9.0, 500.0, t.text_muted)),
        );
    }
    let mut handle = el().w(16.0).h(METER).child(ticks(16.0));
    let mut readout = "Voice".to_owned();
    if let Some((volume, set)) = channel.fader {
        let at = position(volume as f32);
        readout = format!("{:.0}%", volume * 100.0);
        handle = handle
            .key(format!("fader-{}", channel.key))
            .role("slider")
            .label(channel.name)
            .focusable(true)
            .range_value(volume, 0.0, 1.0)
            .range_step(0.01)
            .cursor(Cursor::Pointer)
            .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
                if let (Some(c), true) = (&mut s.clip, d.h > 0.0) {
                    set(c, volume_at(1.0 - d.y / d.h));
                }
            })
            .on_step(move |s: &mut Editor, steps, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    set(c, (volume + 0.01 * f64::from(steps)).clamp(0.0, 1.0));
                }
            })
            .child(
                el().absolute(0.0, (1.0 - at) * (METER - 8.0))
                    .size(16.0, 8.0)
                    .radius(4.0)
                    .fill(Color::WHITE)
                    .border(1.0, Color::BLACK.alpha(0.35))
                    .inert(),
            );
    }
    let mut column = col()
        .gap(6.0)
        .items_center()
        .child(row().gap(4.0).child(handle).child(meter).child(scale))
        .child(w::label(channel.name, 11.0, 600.0, t.text))
        .child(w::label(&readout, 11.0, 500.0, t.text_muted));
    let toggle = el()
        .size(26.0, 20.0)
        .radius(5.0)
        .center()
        .fill(if channel.muted { t.danger } else { t.hover })
        .child(w::label(
            "M",
            11.0,
            700.0,
            if channel.muted {
                Color::WHITE
            } else {
                t.text_secondary
            },
        ));
    column = column.child(match channel.mute {
        Some(mute) => toggle
            .key(format!("mute-{}", channel.key))
            .role("button")
            .label(format!("Mute {}", channel.name))
            .checked(channel.muted)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    mute(c);
                }
            }),
        None => el().size(26.0, 20.0),
    });
    column
}

fn mixer(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let [voice, music, master] = c.levels();
    let mut channels = Vec::new();
    if m.has_audio_track() {
        channels.push(Channel {
            key: "voice",
            name: "Recording",
            level: voice,
            fader: None,
            muted: m.audio_mode == AudioMode::Muted,
            mute: Some(|c| c.mute(c.model.audio_mode != AudioMode::Muted)),
        });
    }
    if m.sound.background_file.is_some() {
        channels.push(Channel {
            key: "music",
            name: "Music",
            level: music,
            fader: Some((m.sound.background_volume, |c, v| {
                c.model.sound.background_volume = v
            })),
            muted: m.sound.mute_background,
            mute: Some(|c| c.model.sound.mute_background = !c.model.sound.mute_background),
        });
    }
    channels.push(Channel {
        key: "master",
        name: "Master",
        level: master,
        fader: Some((m.sound.volume, |c, v| {
            c.model.sound.volume = v;
            c.player.set_volume(v as f32);
        })),
        muted: false,
        mute: None,
    });
    let mut desk = row().w_full().gap(14.0).justify_center();
    for channel in channels {
        desk = desk.child(strip(channel, t));
    }
    w::section("mixer", t)
        .gap(8.)
        .child(w::section_header("Mixer", t))
        .child(desk)
}

impl Editor {
    fn choose_music(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose background music".into(),
            ..Default::default()
        }
        .filter("Audio", &MUSIC_TYPES);
        tx.open_file(options, |s: &mut Editor, result, _: &mut Tx| match result {
            Ok(Some(path)) => {
                if let Some(c) = &mut s.clip {
                    c.model.sound.background_file = Some(path);
                }
            }
            Ok(None) => {}
            Err(e) => s.status = format!("Music picker: {e}"),
        });
    }
}

/// Click sound controls live with the other click settings on the Cursor tab.
pub(super) fn click_sound(c: &Clip, t: &Theme) -> El {
    let settings = &c.model.sound;
    let on = settings.click_sound.is_some();
    let mut section = w::section("click-sound", t)
        .gap(6.0)
        .child(w::section_header("Click sound", t))
        .child(choices(
            "click-sound-kind",
            &[("Off", false), ("Soft", true)],
            on,
            Clip::set_click_sound,
            t,
        ));
    if on {
        section = section
            .child(percent(
                "click-volume",
                "Volume",
                settings.click_sound_volume,
                t,
                |c, v| c.model.sound.click_sound_volume = v,
            ))
            .child(
                w::text_button("click-preview", "Preview", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &s.clip {
                            sound::preview_click(c.model.sound.click_sound_volume);
                        }
                    },
                ),
            );
    }
    section
}

pub(super) fn panel(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let mut panel = col().w_full().gap(12.).child(mixer(c, t));

    if let Some(Pick::Voice(i)) = c.audio {
        if m.has_audio_track() && i < m.segments_kept.len() {
            let muted = m.segment_is_muted(i);
            panel = panel.child(w::section("clip-sound", t).child(
                w::toggle_button("clip-mute", "Mute this clip", muted, t).on_press(
                    move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.selected_segment = Some(i);
                            c.model.set_selected_clip_muted(!muted);
                            c.model.selected_segment = None;
                            c.sync_audio();
                        }
                    },
                ),
            ));
        }
    }

    if m.has_audio_track() {
        let mut modes = w::section("microphone", t)
            .gap(6.)
            .child(w::section_header("Microphone", t));
        for pair in MicPreset::ALL.chunks(2) {
            let mut line = row().w_full().gap(6.);
            for &preset in pair {
                let active = m.sound.microphone_preset == preset;
                line = line.child(
                    w::text_button(format!("mic-{preset:?}"), preset.label(), t, false)
                        .grow(1.)
                        .w(0.)
                        .checked(active)
                        .fill(if active { t.selected } else { t.hover })
                        .border(
                            1.,
                            if active {
                                t.text.alpha(0.55)
                            } else {
                                Color::TRANSPARENT
                            },
                        )
                        .help(preset.description())
                        .on_press(move |s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.model.sound.microphone_preset = preset;
                            }
                        }),
                );
            }
            modes = modes.child(line);
        }
        modes = modes.child(w::label(
            &m.sound.microphone_preset.summary(),
            12.,
            400.,
            t.text_muted,
        ));
        panel = panel.child(w::group_divider(t)).child(modes);
    }

    let file = m.sound.background_file.as_ref();
    let name = file.and_then(|p| p.file_name()).map_or_else(
        || "Select music…".into(),
        |n| n.to_string_lossy().into_owned(),
    );
    let mut music = w::section("music", t)
        .gap(6.)
        .child(w::section_header("Background music", t))
        .child(
            w::text_button("music-file", name, t, false)
                .w_full()
                .on_press(Editor::choose_music),
        );
    if file.is_some() {
        music = music.child(
            w::text_button("music-remove", "Remove music", t, false).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.model.sound.background_file = None;
                    }
                },
            ),
        );
    }
    panel.child(w::group_divider(t)).child(music)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_positions_and_volumes_agree() {
        assert_eq!(volume_at(1.0), 1.0);
        assert_eq!(volume_at(0.0), 0.0);
        assert_eq!(position(1.0), 1.0);
        for volume in [0.05, 0.25, 0.5, 0.8] {
            assert_eq!(volume_at(position(volume as f32)), volume);
        }
    }
}
