// Windows cursor overlay track: rendered to a raw RGBA scratch file that
use super::model::VideoEditState;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A cursor track being rendered for ffmpeg to read.
#[derive(Debug)]
pub struct ActiveCursorTrack {
    path: PathBuf,
    writer: Option<JoinHandle<()>>,
}

impl ActiveCursorTrack {
    pub fn start(
        state: &VideoEditState,
        start: f64,
        end: f64,
        width: u32,
        height: u32,
        skip_ripple_ring: bool,
    ) -> Result<Self, String> {
        Self::start_with_view(state, start, end, width, height, skip_ripple_ring, false)
    }

    pub(super) fn start_with_view(
        state: &VideoEditState,
        start: f64,
        end: f64,
        width: u32,
        height: u32,
        skip_ripple_ring: bool,
        source_space: bool,
    ) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!(
            "apexshot-cursor-{}-{}.rgba",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let file = std::fs::File::create(&path)
            .map_err(|err| format!("failed to create cursor track file: {err}"))?;
        let state = state.clone();
        let track_path = path.clone();
        let writer = std::thread::Builder::new()
            .name("cursor-track".into())
            .spawn(move || {
                let mut sink = std::io::BufWriter::new(file);
                if let Err(err) = super::cursor_export::write_rgba_track_with_view(
                    &state,
                    start,
                    end,
                    (width, height),
                    skip_ripple_ring,
                    source_space,
                    &mut sink,
                ) {
                    eprintln!("[export] cursor track: {err}");
                }
                let _ = std::io::Write::flush(&mut sink);
                let _ = track_path;
            })
            .map_err(|err| format!("failed to spawn the cursor track writer: {err}"))?;
        Ok(Self {
            path,
            writer: Some(writer),
        })
    }

    /// The input name ffmpeg opens for the rendered track.
    pub fn input_arg(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// Wait for the renderer to finish. The file is read by ffmpeg after it is
    /// complete on Windows, so this runs before ffmpeg starts.
    pub fn finish(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl Drop for ActiveCursorTrack {
    fn drop(&mut self) {
        self.finish();
        let _ = std::fs::remove_file(&self.path);
    }
}
