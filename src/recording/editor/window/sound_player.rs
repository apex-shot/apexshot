const SYNC_TOLERANCE_SECONDS: f64 = 0.3;

#[cfg(not(windows))]
include!("sound_player_unix.rs");
#[cfg(windows)]
include!("sound_player_windows.rs");

fn playback_available() -> bool {
    available()
}

/// Whether the running player should be replaced: none is running, the sound
/// changed, or the playhead has left the position the sound predicts.
fn needs_restart(running: bool, same_key: bool, started: Option<(f64, f64)>, time: f64) -> bool {
    if !running || !same_key {
        return true;
    }
    let Some((elapsed, at)) = started else {
        return true;
    };
    (time - (at + elapsed)).abs() > SYNC_TOLERANCE_SECONDS
}

/// Keeps one player running while the preview plays, restarting it on a seek or
/// on an edit that changes the sound.
pub(in crate::recording::editor) struct SoundSync {
    player: RefCell<Option<SoundPlayer>>,
    key: RefCell<Option<String>>,
    started: Cell<Option<(Instant, f64)>>,
    failed: RefCell<Option<String>>,
    click: RefCell<Option<PathBuf>>,
}

impl SoundSync {
    pub fn new() -> Self {
        Self {
            player: RefCell::new(None),
            key: RefCell::new(None),
            started: Cell::new(None),
            failed: RefCell::new(None),
            click: RefCell::new(None),
        }
    }

    pub fn available(&self) -> bool {
        playback_available()
    }

    pub fn update(&self, playing: bool, time: f64, key: String, plan: impl FnOnce() -> SoundPlan) {
        if !playing {
            self.stop();
            return;
        }
        if self.failed.borrow().as_deref() == Some(key.as_str()) {
            return;
        }
        let running = self.player.borrow().is_some();
        let same_key = self.key.borrow().as_deref() == Some(key.as_str());
        let started = self
            .started
            .get()
            .map(|(instant, at)| (instant.elapsed().as_secs_f64(), at));
        if !needs_restart(running, same_key, started, time) {
            return;
        }
        self.player.borrow_mut().take();
        *self.key.borrow_mut() = Some(key.clone());
        self.started.set(Some((Instant::now(), time)));
        let plan = plan();
        let click = self.click_path(&plan);
        if let Some(graph) = plan.graph_from(time, click.as_deref(), 0) {
            *self.player.borrow_mut() = SoundPlayer::start(graph);
        }
        if self.player.borrow().is_none() {
            *self.failed.borrow_mut() = Some(key);
        }
    }

    pub fn stop(&self) {
        self.player.borrow_mut().take();
        *self.key.borrow_mut() = None;
        self.started.set(None);
    }

    fn click_path(&self, plan: &SoundPlan) -> Option<PathBuf> {
        if !plan.has_cues() {
            return None;
        }
        if let Some(path) = self.click.borrow().as_ref() {
            return Some(path.clone());
        }
        let path =
            std::env::temp_dir().join(format!("apexshot-preview-click-{}.wav", std::process::id()));
        std::fs::write(&path, CLICK_WAV).ok()?;
        *self.click.borrow_mut() = Some(path.clone());
        Some(path)
    }
}

impl Default for SoundSync {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SoundSync {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::{needs_restart, SYNC_TOLERANCE_SECONDS};

    #[test]
    fn a_running_player_keeps_going_while_the_playhead_agrees() {
        assert!(!needs_restart(true, true, Some((1.0, 2.0)), 3.0));
    }

    #[test]
    fn a_playhead_off_the_sound_restarts_it() {
        assert!(needs_restart(
            true,
            true,
            Some((1.0, 2.0)),
            3.0 + SYNC_TOLERANCE_SECONDS + 0.01
        ));
        assert!(needs_restart(true, true, Some((1.0, 2.0)), 2.0));
    }

    #[test]
    fn a_changed_sound_or_a_stopped_player_restarts_it() {
        assert!(needs_restart(false, true, Some((1.0, 2.0)), 3.0));
        assert!(needs_restart(true, false, Some((1.0, 2.0)), 3.0));
        assert!(needs_restart(true, true, None, 3.0));
    }

    #[test]
    fn a_missing_click_plan_needs_no_file() {
        let sync = super::SoundSync::new();
        let plan = crate::recording::editor::sound::SoundPlan::from_state(
            &crate::recording::editor::model::VideoEditState::new(
                crate::recording::editor::model::VideoMetadata {
                    path: std::env::temp_dir().join("apexshot-sound-sync.mp4"),
                    duration_seconds: 2.0,
                    width: 640,
                    height: 480,
                    file_size_bytes: 1,
                    has_audio: false,
                    frame_rate: 30.0,
                },
            ),
        );
        assert!(
            sync.click_path(&plan).is_none(),
            "a plan without cues writes nothing"
        );
    }
}
