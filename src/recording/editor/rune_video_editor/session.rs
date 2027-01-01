//! Open and save the existing video project format. Unsupported timelines
//! belong in the default editor, never a partially restored Rune session.
use super::{project, VideoEditState};
use crate::recording::editor::model::{VideoBackground, MAX_CLIP_SPEED, MIN_CLIP_SPEED};
use project::{AudioFile, BackgroundFile, DimensionFile, VideoProjectFile};
use rune::Tx;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// This recording's project holds something only the full editor can show.
#[derive(Debug)]
pub(super) struct NeedsFullEditor(pub PathBuf);

impl std::fmt::Display for NeedsFullEditor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Open {} in the classic editor", self.0.display())
    }
}

impl std::error::Error for NeedsFullEditor {}

fn edits(m: &VideoEditState) -> VideoProjectFile {
    let mut file = m.to_project();
    // Navigation alone must not create or rewrite a project.
    file.playhead_seconds = 0.;
    file.selected_zoom = None;
    file.timeline_scroll_seconds = 0.;
    file.timeline_scale = 0.;
    file
}

pub(super) struct Autosave {
    saved: VideoProjectFile,
    observed: Option<VideoProjectFile>,
    deadline: Option<Instant>,
    next_check: Instant,
}

impl Autosave {
    pub(super) fn new(m: &VideoEditState) -> Self {
        Self {
            saved: edits(m),
            observed: None,
            deadline: None,
            next_check: Instant::now(),
        }
    }

    pub(super) fn poll(&mut self, m: &mut VideoEditState, tx: &mut Tx) -> anyhow::Result<()> {
        let now = Instant::now();
        // Sampling avoids a filesystem probe for every frame of playback.
        if now < self.next_check {
            tx.wake_after(self.next_check - now);
            return Ok(());
        }
        self.next_check = now + Duration::from_millis(250);
        let current = edits(m);
        if current == self.saved {
            self.observed = None;
            self.deadline = None;
            return Ok(());
        }
        if self.observed.as_ref() != Some(&current) {
            self.observed = Some(current);
            self.deadline = Some(now + Duration::from_millis(750));
        }
        if let Some(deadline) = self.deadline {
            if now >= deadline {
                self.persist(m, false)?;
            } else {
                tx.wake_after(deadline - now);
            }
        }
        Ok(())
    }

    /// Give up on the pending edit, so closing no longer tries to write it.
    pub(super) fn abandon(&mut self, m: &VideoEditState) {
        self.saved = edits(m);
    }

    pub(super) fn persist(&mut self, m: &mut VideoEditState, force: bool) -> anyhow::Result<()> {
        let current = edits(m);
        self.deadline = None;
        if !force && current == self.saved {
            return Ok(());
        }
        anyhow::ensure!(
            self.saved.source_path == current.source_path
                && self.saved.source_size == current.source_size
                && self.saved.source_mtime_secs == current.source_mtime_secs,
            "The recording changed on disk. Reopen it before saving."
        );
        save(m)?;
        self.saved = current;
        self.observed = None;
        Ok(())
    }
}

impl super::Editor {
    /// Write any pending edit. On failure the status line says why.
    pub(super) fn flush(&mut self) -> anyhow::Result<()> {
        let Some(c) = &mut self.clip else {
            return Ok(());
        };
        let written = c.autosave.persist(&mut c.model, false);
        if let Err(e) = &written {
            self.status = format!("Not saved: {e}");
        }
        written
    }
}

// Also cover a compositor close, which bypasses the titlebar button.
impl Drop for super::Clip {
    fn drop(&mut self) {
        self.model.redact.cancel_scan();
        if !std::thread::panicking() {
            if let Err(e) = self.autosave.persist(&mut self.model, false) {
                eprintln!("Could not autosave recording: {e}");
            }
        }
    }
}

pub(super) fn read(path: &Path) -> anyhow::Result<Option<VideoProjectFile>> {
    let saved = project::load_project(path);
    let readable = match &saved {
        Some(file) => supported(file),
        None => !project::project_path_for_video(path).try_exists()?,
    };
    if !readable {
        return Err(NeedsFullEditor(path.to_path_buf()).into());
    }
    Ok(saved)
}

pub(super) fn supported(file: &VideoProjectFile) -> bool {
    if file.version != project::VIDEO_PROJECT_VERSION
        || file.crop.is_some_and(|crop| {
            crop.width < 2
                || crop.height < 2
                || [crop.x, crop.y, crop.width, crop.height]
                    .iter()
                    .any(|x| x % 2 != 0)
        })
        || !file.extra_media.is_empty()
        || file.video_hidden
        || file.video_locked
        || file.audio_removed
        || file.audio_locked
        || file.zoom_hidden
        || file.zoom_locked
        || file.audio_mode == AudioFile::Mono
        || (file.dimension_preset == DimensionFile::Custom
            && (!(16..=7680).contains(&file.custom_width)
                || !(16..=7680).contains(&file.custom_height)))
        || file.frozen_segment.is_some()
        || file.freeze_tail != 0.0
        || file.timeline_offset_seconds != 0.0
        || file
            .zoom_clips
            .iter()
            .any(|z| z.rotation_x != 0.0 || z.rotation_y != 0.0 || z.rotation_z != 0.0)
    {
        return false;
    }
    match &file.background {
        BackgroundFile::None
        | BackgroundFile::Plain { .. }
        | BackgroundFile::GradientSpec {
            kind: project::GradientKindFile::Points,
            ..
        } => {}
        // A bundled wallpaper may be stored by bare name; resolve it as the
        // full editor does.
        BackgroundFile::Wallpaper { .. }
            if matches!(
                project::background_from_file(file.background.clone()),
                VideoBackground::Wallpaper(path) if path.is_file()
            ) => {}
        _ => return false,
    }
    // The Rune sequence closes gaps, while the full editor also supports
    // independently placed clips. Check every array before indexing by cut.
    // Released versions never wrote `segment_cursor_hidden`; `apply_project`
    // fills it in, so its length does not matter here.
    let n = file.cuts.len() + 1;
    if [
        file.segments_kept.len(),
        file.segment_order.len(),
        file.segment_starts.len(),
        file.segment_speeds.len(),
        file.segment_muted.len(),
    ]
    .into_iter()
    .any(|len| len != n)
        || !file.segments_kept.contains(&true)
    {
        return false;
    }
    let mut bounds = Vec::with_capacity(n + 1);
    bounds.push(file.trim_start_seconds);
    bounds.extend_from_slice(&file.cuts);
    bounds.push(file.trim_end_seconds);
    if bounds[0] < 0.0 || bounds.windows(2).any(|p| p[1] <= p[0]) {
        return false;
    }
    let mut visited = vec![false; n];
    let mut start = 0.0;
    for &i in &file.segment_order {
        if i >= n
            || visited[i]
            || !(MIN_CLIP_SPEED..=MAX_CLIP_SPEED).contains(&file.segment_speeds[i])
            || (file.segment_starts[i] - start).abs() > 1e-6
        {
            return false;
        }
        visited[i] = true;
        if file.segments_kept[i] {
            start += (bounds[i + 1] - bounds[i]) / file.segment_speeds[i];
        }
    }
    true
}

pub(super) fn restore(m: &mut VideoEditState) -> anyhow::Result<()> {
    if let Some(file) = read(&m.metadata.path)? {
        // A project longer than the recording, or cropped outside it, is left
        // to the full editor as well.
        let crop_fits = file.crop.is_none_or(|crop| {
            crop.x
                .checked_add(crop.width)
                .is_some_and(|right| right <= m.metadata.width)
                && crop
                    .y
                    .checked_add(crop.height)
                    .is_some_and(|bottom| bottom <= m.metadata.height)
        });
        if !crop_fits || file.trim_end_seconds > m.metadata.duration_seconds + 1e-6 {
            return Err(NeedsFullEditor(m.metadata.path.clone()).into());
        }
        m.apply_project(file.clone());
        // Keep the precise on-disk values for conflict detection, before
        // normalization of older fields by the model.
        m.project_sync.adopt(Some(file));
    } else {
        // New recordings open on the user's default look, unless it needs
        // something only the full editor can show.
        let mut styled = m.clone();
        crate::recording::editor::presets::apply_default_preset(&mut styled);
        if supported(&styled.to_project()) {
            *m = styled;
        }
        m.suggest_zooms_on_open(
            crate::config::load_config().rec_video_auto_zoom_on_import,
            false,
        );
    }
    if m.selected_zoom.is_none() {
        m.selected_segment = m
            .segment_order
            .iter()
            .copied()
            .find(|&i| m.segments_kept[i]);
    }
    Ok(())
}

pub(super) fn save(m: &mut VideoEditState) -> anyhow::Result<()> {
    let path = &m.metadata.path;
    // Compared with the file itself: whether this editor can reopen it must
    // never decide whether an edit is written.
    let on_disk = project::load_project(path);
    anyhow::ensure!(
        on_disk.as_ref() == m.project_sync.baseline()
            && (on_disk.is_some() || !project::project_path_for_video(path).try_exists()?),
        "Project changed in another window. Reopen it before saving."
    );
    let file = m.to_project();
    anyhow::ensure!(
        file.source_is_current(),
        "Cannot save this edit without its original recording"
    );
    project::save_project(path, &file)?;
    let saved = project::load_project(path)
        .ok_or_else(|| anyhow::anyhow!("Cannot read the saved project"))?;
    m.project_sync.adopt(Some(saved));
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::recording::editor::VideoMetadata;

    fn example() -> VideoEditState {
        at(Path::new("rune-project-test.mp4"))
    }

    fn at(path: &Path) -> VideoEditState {
        VideoEditState::new(VideoMetadata {
            path: path.to_path_buf(),
            width: 1280,
            height: 720,
            duration_seconds: 8.0,
            file_size_bytes: 0,
            frame_rate: 30.0,
            has_audio: true,
        })
    }

    #[test]
    fn navigation_is_not_an_edit_but_changing_the_look_is() {
        let mut m = example();
        let before = edits(&m);
        m.playhead_seconds = 2.;
        m.timeline_scroll_seconds = 1.;
        m.timeline_scale = 40.;
        assert_eq!(edits(&m), before);
        m.background_padding += 1.;
        assert_ne!(edits(&m), before);
    }

    #[test]
    fn a_packed_edit_round_trips_but_a_gap_needs_the_full_editor() {
        let mut m = example();
        m.add_cut(2.0);
        m.selected_segment = Some(0);
        m.set_selected_clip_speed(2.0);
        let file = m.to_project();
        assert!(supported(&file));
        let mut restored = example();
        restored.apply_project(file);
        assert_eq!(
            m.ordered_placed_segments(),
            restored.ordered_placed_segments()
        );
        restored.set_segment_start(1, 3.0);
        assert!(!supported(&restored.to_project()));
    }

    #[test]
    fn crop_and_custom_frame_survive_a_project_round_trip() {
        let mut m = example();
        m.set_crop(103., 51., 801., 601.);
        m.apply_aspect_ratio(1000, 1500);
        m.sound.volume = 0.65;
        let file = m.to_project();
        assert!(supported(&file));
        let mut restored = example();
        restored.apply_project(file);
        assert_eq!(restored.crop_or_full(), (102., 50., 800., 600.));
        assert_eq!(restored.output_dimensions(), (1000, 1500));
        assert_eq!(restored.sound.volume, 0.65);
    }

    #[test]
    fn gradient_points_survive_a_project_round_trip() {
        use crate::recording::editor::model::{
            GradientKind, GradientStop, VideoBackground, VideoGradient,
        };
        let mut m = example();
        m.background = VideoBackground::Gradient(VideoGradient {
            kind: GradientKind::Points,
            stops: vec![
                GradientStop::point(0.2, 0.3, 1, 2, 3),
                GradientStop::point(0.8, 0.7, 80, 90, 100),
            ],
            angle_degrees: 0.,
            reversed: false,
        });
        let file = m.to_project();
        assert!(supported(&file));
        let mut restored = example();
        restored.apply_project(file);
        assert_eq!(restored.background, m.background);
        // Other gradient kinds cannot be edited as points without losing their stops.
        m.background = VideoBackground::Gradient(VideoGradient::default());
        assert!(!supported(&m.to_project()));
    }

    #[test]
    fn every_sound_setting_stays_editable_after_a_round_trip() {
        use crate::recording::editor::sound::MicPreset;
        let mut m = example();
        m.sound.microphone_preset = MicPreset::Podcast;
        m.sound.background_file = Some("music.mp3".into());
        m.sound.background_volume = 0.4;
        m.sound.click_sound = Some("soft".into());
        let file = m.to_project();
        assert!(supported(&file));
        let mut restored = example();
        restored.apply_project(file);
        assert_eq!(restored.sound, m.sound);
    }

    /// The keys a v0.4.1 project holds, for a recording cut at two seconds.
    /// The source fields are filled in by [`released_project`].
    const RELEASED_PROJECT: &str = r#"{
        "version": 1,
        "title": "Demo",
        "trim_start_seconds": 0.0,
        "trim_end_seconds": 8.0,
        "cuts": [2.0],
        "freeze_tail": 0.0,
        "frozen_segment": null,
        "segments_kept": [true, true],
        "segment_order": [0, 1],
        "segment_starts": [0.0, 2.0],
        "segment_speeds": [1.0, 1.0],
        "segment_muted": [false, true],
        "timeline_offset_seconds": 0.0,
        "zoom_clips": [{
            "start": 1.0, "end": 3.0, "scale": 2.0, "center": [640.0, 360.0],
            "ease_ms": 400, "easing": "glide", "mode": "manual",
            "rotation_x": 0.0, "rotation_y": 0.0, "rotation_z": 0.0,
            "perspective": 0.0, "instant": false, "hidden": false, "origin": "user"
        }],
        "zoom_camera": {"speed": 1.0, "smoothness": 0.5, "start_early": false, "motion_blur": 0.0},
        "zoom_classic": false,
        "zoom_hidden": false,
        "redaction_look": {"style": "pixelate", "strength": 0.5},
        "zoom_locked": false,
        "zoom_suggestions_reviewed": true,
        "last_edited_zoom_style": null,
        "crop": null,
        "background": {"type": "plain", "r": 12, "g": 34, "b": 56},
        "background_padding": 40.0,
        "sound": {
            "volume": 1.0, "microphone_preset": "off", "background_file": null,
            "background_volume": 0.05, "mute_background": false,
            "click_sound": null, "click_sound_volume": 0.25
        },
        "background_corner_radius": 0.0,
        "dimension_preset": "original",
        "custom_width": 1280,
        "custom_height": 720,
        "quality": 26,
        "audio_mode": "unchanged",
        "audio_removed": false,
        "audio_locked": false,
        "video_locked": false,
        "video_hidden": false,
        "extra_media": [],
        "playhead_seconds": 0.0,
        "timeline_scale": 1.0,
        "timeline_scroll_seconds": 0.0,
        "selected_zoom": null,
        "cursor_theme": "adwaita",
        "cursor_size": 1.5,
        "cursor_speed": 1.0,
        "cursor_shadow": 0.5,
        "cursor_smooth": 0.5,
        "cursor_hidden": false,
        "cursor_hide_idle": false,
        "cursor_idle_ms": 2000.0,
        "cursor_click_effect": "ripple",
        "cursor_click_intensity": 0.5,
        "cursor_click_color": [255, 255, 255],
        "cursor_click_scale": 1.0,
        "cursor_click_opacity": 1.0,
        "cursor_click_duration_ms": 500,
        "cursor_rotation_mode": "velocity",
        "cursor_rotate_on_x_movement_ratio": 0.5,
        "cursor_base_rotation_deg": 0.0,
        "cursor_always_use_default": false,
        "cursor_remove_shake_threshold": 2.0,
        "cursor_stop_movement_in_last_part_ms": 0.0,
        "cursor_loop_position_before_end_ms": null
    }"#;

    fn released_project(video: &Path) -> serde_json::Value {
        let source = at(video).to_project();
        let mut file: serde_json::Value = serde_json::from_str(RELEASED_PROJECT).unwrap();
        file["source_path"] = serde_json::json!(source.source_path);
        file["source_size"] = source.source_size.into();
        file["source_mtime_secs"] = source.source_mtime_secs.into();
        file
    }

    /// A scratch recording; dropping it removes it and its saved project.
    pub(in super::super) struct Recording(pub(in super::super) std::path::PathBuf);

    impl Recording {
        pub(in super::super) fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("apexshot-rune-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let video = folder.join("recording.mp4");
            std::fs::write(&video, b"not decoded").unwrap();
            Self(video)
        }

        fn write_project(&self, file: &serde_json::Value) {
            let path = project::project_path_for_video(&self.0);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file.to_string()).unwrap();
        }

        pub(in super::super) fn open(&self) -> anyhow::Result<VideoEditState> {
            let mut m = at(&self.0);
            restore(&mut m)?;
            Ok(m)
        }
    }

    impl Drop for Recording {
        fn drop(&mut self) {
            project::delete_project(&self.0);
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn a_project_saved_by_the_released_app_opens_and_saves_here() {
        let recording = Recording::new("released");
        recording.write_project(&released_project(&recording.0));

        let mut m = recording.open().unwrap();
        assert_eq!(m.cuts, [2.0]);
        assert_eq!(m.segment_cursor_hidden, [false, false]);
        assert!(m.segment_is_muted(1));
        assert_eq!(m.zoom_clips.len(), 1);

        m.background_padding = 80.0;
        save(&mut m).unwrap();
        assert_eq!(recording.open().unwrap().background_padding, 80.0);
    }

    #[test]
    fn a_hidden_zoom_saves_and_reopens_here() {
        let recording = Recording::new("hidden-zoom");
        let mut m = recording.open().unwrap();
        m.place_manual_zoom_at_playhead((640.0, 360.0)).unwrap();
        m.set_zoom_hidden(0, true);
        save(&mut m).unwrap();
        assert!(recording.open().unwrap().zoom_clips[0].hidden);
    }

    #[test]
    fn an_edit_this_editor_cannot_reopen_is_still_written() {
        let recording = Recording::new("unsupported");
        let mut m = recording.open().unwrap();
        m.add_cut(2.0);
        // A gap between clips belongs to the full editor.
        m.set_segment_start(1, 3.0);
        save(&mut m).unwrap();
        assert!(recording.open().is_err());
        assert_eq!(
            project::load_project(&recording.0).unwrap().segment_starts,
            [0.0, 3.0]
        );
        // The next change still saves over this window's own write.
        m.background_padding = 12.0;
        save(&mut m).unwrap();
    }

    #[test]
    fn another_windows_save_is_not_overwritten() {
        let recording = Recording::new("conflict");
        let mut first = recording.open().unwrap();
        let mut second = recording.open().unwrap();
        first.background_padding = 12.0;
        save(&mut first).unwrap();
        second.background_padding = 34.0;
        assert!(save(&mut second).is_err());
        assert_eq!(recording.open().unwrap().background_padding, 12.0);
    }

    #[test]
    fn invalid_orders_and_unsupported_layers_are_not_opened_as_raw_video() {
        let mut file = example().to_project();
        file.segment_order[0] = 1;
        assert!(!supported(&file));
        file.segment_order[0] = 0;
        file.webcam_clip = Some("camera.mp4".into());
        assert!(supported(&file));
        file.video_hidden = true;
        assert!(!supported(&file));
    }
}
