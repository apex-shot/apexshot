//! Sound panel, and preview playback of the composition's own mix.
use super::{
    theme::Theme,
    view::{choices, percent},
    widgets as w, AudioMode, Clip, Editor,
};
use crate::recording::editor::sound::{self, MicPreset, SoundPlan, CLICK_SOFT};
use rune::{col, row, El, FileDialogOptions, Tx};

const MUSIC_TYPES: [&str; 7] = ["mp3", "wav", "m4a", "aac", "ogg", "flac", "opus"];

impl Clip {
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
    let mut voice = w::section("audio", t)
        .gap(8.)
        .child(w::section_header("Recording audio", t));
    if m.has_audio_track() {
        voice = voice
            .child(percent("volume", "Volume", m.sound.volume, t, |c, v| {
                c.model.sound.volume = v;
                c.player.set_volume(v as f32);
            }))
            .child(w::property_row(
                "Sound",
                choices(
                    "audio-keep",
                    &[("Keep", false), ("Mute", true)],
                    m.audio_mode == AudioMode::Muted,
                    Clip::mute,
                    t,
                ),
                t,
            ));
    } else {
        voice = voice.child(w::label(
            "This recording has no sound.",
            12.,
            400.,
            t.text_muted,
        ));
    }

    let mut panel = col().w_full().gap(12.).child(voice);

    if m.has_audio_track() {
        let mut modes = w::section("microphone", t)
            .gap(6.)
            .child(w::section_header("Microphone", t));
        for pair in MicPreset::ALL.chunks(2) {
            let mut line = row().w_full().gap(6.);
            for &preset in pair {
                line = line.child(
                    w::text_button(
                        format!("mic-{preset:?}"),
                        preset.label(),
                        t,
                        m.sound.microphone_preset == preset,
                    )
                    .grow(1.)
                    .w(0.)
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
        music = music
            .child(percent(
                "music-volume",
                "Volume",
                m.sound.background_volume,
                t,
                |c, v| c.model.sound.background_volume = v,
            ))
            .child(
                w::toggle_button("music-mute", "Mute music", m.sound.mute_background, t).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.sound.mute_background = !c.model.sound.mute_background;
                        }
                    },
                ),
            )
            .child(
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
