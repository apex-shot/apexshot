//! The edits saved beside an image: reopening it with them and keeping them
//! written, when and what the GTK editor writes.
//!
//! The stored original is the picture without its annotations, redactions
//! included, so it is only ever opened together with them.

use std::path::Path;
use std::sync::{Arc, Mutex};

use image::RgbaImage;

use super::motion::export::project;
use crate::annotations::{
    AnnotationError, AnnotationFile, ImageSessionSnapshot, ObfuscateMethod, SerializableAnnotation,
};
use crate::capture::editor::color::MIN_OBFUSCATE_AMOUNT;
use crate::capture::editor::motion_project::{
    load_project, persist_motion_session, to_project, MotionProjectFile,
};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{AnnotationAction, BackgroundStyle, SourceUpscale};
use crate::capture::editor::window::background_panel::{
    persisted_shadows, sync_motion_appearance_to_static, sync_static_appearance_to_motion,
};
use crate::capture::editor::window::events::output::persist_image_session;
use crate::capture::editor::EditorError;
use crate::recording::editor::model::MotionState;

/// How long a change must hold still before it is written on its own.
const SETTLE_SECONDS: f64 = 2.0;

/// The saved record of the open document.
pub(super) struct Session {
    /// The document as it was opened.
    baseline: ImageSessionSnapshot,
    last_written: ImageSessionSnapshot,
    seen: ImageSessionSnapshot,
    seen_at: f64,
    /// Newest write asked for; an older one still waiting is dropped.
    writes: Writes,
    /// The Motion project the image came with.
    saved_motion: Option<MotionState>,
    /// The Motion look the opened document stands for.
    seed: MotionState,
    opened_motion: MotionProjectFile,
    stored_motion: MotionProjectFile,
}

/// What an export has to write beside the pictures.
#[derive(Default)]
pub(super) struct Record {
    pub(super) writes: Writes,
    pub(super) motion: Option<MotionState>,
}

/// The parts of a Motion document a project file keeps.
pub(super) fn motion_content(motion: &MotionState) -> MotionProjectFile {
    to_project(motion, Path::new(""))
}

/// Reads the image's Motion project. As in the GTK editor its look replaces
/// the still's, unless the file already shows it.
pub(super) fn restore_motion(
    editor: &mut EditorState,
    path: &Path,
    apply_look: bool,
) -> Option<MotionState> {
    let project = load_project(path)?;
    let mut motion = MotionState::default();
    sync_static_appearance_to_motion(
        editor,
        &mut motion.appearance,
        &mut motion.frame,
        &mut motion.scene_shadow,
    );
    motion.watermark = editor.watermark.clone();
    project.apply_to(&mut motion);
    motion.appearance.source_upscale = SourceUpscale::Off;
    if apply_look {
        let style = editor.background_style.clone();
        sync_motion_appearance_to_static(
            &motion.appearance,
            &motion.frame,
            &motion.scene_shadow,
            editor,
        );
        editor.watermark = motion.watermark.clone();
        // A picture that has since gone cannot be drawn.
        if matches!(&editor.background_style, BackgroundStyle::Wallpaper(path) if !path.is_file()) {
            editor.background_style = style;
        }
    }
    Some(motion)
}

/// Held while a record is written, so writes never interleave.
pub(super) type Writes = Arc<Mutex<Queue>>;

#[derive(Default)]
pub(super) struct Queue {
    /// The newest write asked for; an older one still waiting is dropped.
    asked: u64,
    /// The newest write known to be on disk.
    written: u64,
}

fn snapshot(editor: &EditorState) -> ImageSessionSnapshot {
    let (shadow_profile, cast_light) = persisted_shadows(editor);
    ImageSessionSnapshot::from_editor(
        editor.base_image.width(),
        editor.base_image.height(),
        &editor.actions,
        &editor.background_style,
        editor.background_padding,
        shadow_profile,
        cast_light,
        editor.background_insert,
        editor.auto_balance,
        editor.background_alignment,
        editor.background_corner_radius,
        editor.background_aspect_ratio,
        editor.static_image_transform,
        editor.source_upscale,
    )
}

/// Writes the record, or drops it when nothing is left to edit again.
fn write(path: &Path, editor: &EditorState, delete: bool) -> bool {
    let result = if !delete {
        persist_image_session(path, editor)
    } else if crate::annotations::annotations_exist(path) {
        crate::annotations::delete_annotations(path)
    } else {
        Ok(())
    };
    if let Err(error) = &result {
        eprintln!("[editor] Warning: Failed to save annotations: {error}");
    }
    result.is_ok()
}

fn locked(writes: &Writes) -> std::sync::MutexGuard<'_, Queue> {
    writes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An export keeps both the source and the exported file re-editable.
pub(super) fn persist_export(
    record: &Record,
    source: &Path,
    destination: &Path,
    editor: &EditorState,
) -> Result<(), AnnotationError> {
    let mut queue = locked(&record.writes);
    queue.asked += 1;
    let separate = !crate::utils::paths_alias(source, destination);
    persist_image_session(source, editor)?;
    if separate {
        persist_image_session(destination, editor)?;
    }
    if let Some(motion) = &record.motion {
        persist_motion_session(motion, source);
        if separate {
            persist_motion_session(motion, destination);
        }
    }
    queue.written = queue.asked;
    Ok(())
}

impl Session {
    pub(super) fn new(editor: &EditorState, saved_motion: Option<MotionState>) -> Self {
        let baseline = snapshot(editor);
        let seed = project(editor, &saved_motion.clone().unwrap_or_default());
        let opened = motion_content(saved_motion.as_ref().unwrap_or(&seed));
        Self {
            last_written: baseline.clone(),
            seen: baseline.clone(),
            baseline,
            seen_at: 0.0,
            writes: Writes::default(),
            saved_motion,
            seed,
            opened_motion: opened.clone(),
            stored_motion: opened,
        }
    }

    /// The Motion project for the document now. Parts of the saved look the
    /// still cannot express (a custom frame) survive until they are changed.
    fn motion(&self, editor: &EditorState, model: &MotionState) -> MotionState {
        let mut motion = project(editor, model);
        if let Some(saved) = &self.saved_motion {
            if motion.appearance == self.seed.appearance {
                motion.appearance = saved.appearance.clone();
            }
            if motion.frame == self.seed.frame {
                motion.frame = saved.frame.clone();
            }
            if motion.scene_shadow == self.seed.scene_shadow {
                motion.scene_shadow = saved.scene_shadow.clone();
            }
            if motion.watermark == self.seed.watermark {
                motion.watermark = saved.watermark.clone();
            }
        }
        motion
    }

    /// As the GTK editor does on close. An untouched image writes nothing.
    pub(super) fn save_motion(&mut self, path: &Path, editor: &EditorState, model: &MotionState) {
        let motion = self.motion(editor, model);
        let content = motion_content(&motion);
        if content != self.stored_motion {
            persist_motion_session(&motion, path);
            self.stored_motion = content;
        }
    }

    pub(super) fn export_record(&mut self, editor: &EditorState, model: &MotionState) -> Record {
        let motion = self.motion(editor, model);
        let content = motion_content(&motion);
        // A project is rewritten even unchanged: an export over the source
        // changes the file it is tied to.
        let keep = self.saved_motion.is_some() || content != self.opened_motion;
        Record {
            writes: self.writes(),
            motion: keep.then_some(motion),
        }
    }

    pub(super) fn writes(&self) -> Writes {
        self.writes.clone()
    }

    /// Whether the document differs from what was opened.
    pub(super) fn edited(&self, editor: &EditorState, model: &MotionState) -> bool {
        snapshot(editor) != self.baseline
            || motion_content(&self.motion(editor, model)) != self.opened_motion
    }

    /// The record on disk now holds `editor`.
    pub(super) fn wrote(&mut self, editor: &EditorState) {
        self.last_written = snapshot(editor);
    }

    fn deletes(&self, current: &ImageSessionSnapshot) -> bool {
        current.is_empty()
            && current.canvas_width == self.baseline.canvas_width
            && current.canvas_height == self.baseline.canvas_height
    }

    /// Crash safety: writes a settled change on a worker. Returns the seconds
    /// still to wait when a change has not settled yet.
    pub(super) fn autosave(&mut self, path: &Path, editor: &EditorState, now: f64) -> Option<f64> {
        let current = snapshot(editor);
        if current != self.seen {
            self.seen = current.clone();
            self.seen_at = now;
        }
        if current == self.last_written {
            return None;
        }
        let wait = self.seen_at + SETTLE_SECONDS - now;
        if wait > 0.0 {
            return Some(wait);
        }
        let delete = self.deletes(&current);
        self.last_written = current;
        let generation = {
            let mut queue = locked(&self.writes);
            queue.asked += 1;
            queue.asked
        };
        let (writes, path, job) = (
            self.writes.clone(),
            path.to_path_buf(),
            editor.export_snapshot(),
        );
        std::thread::spawn(move || {
            let mut queue = locked(&writes);
            if queue.asked == generation && write(&path, &job(), delete) {
                queue.written = generation;
            }
        });
        None
    }

    /// Writes any unsaved change before the document is left behind.
    pub(super) fn save(&mut self, path: &Path, editor: &EditorState) {
        // Supersede a waiting autosave, and wait out one that is writing.
        let writes = self.writes.clone();
        let mut queue = locked(&writes);
        // A superseded or failed autosave never reached the disk.
        let lost = queue.written != queue.asked;
        queue.asked += 1;
        let current = snapshot(editor);
        if current == self.last_written && !lost {
            queue.written = queue.asked;
            return;
        }
        if write(path, editor, self.deletes(&current)) {
            queue.written = queue.asked;
            self.last_written = current;
        }
    }
}

/// What the editor starts from for one image.
pub(super) struct Opened {
    pub image: RgbaImage,
    pub edits: Option<AnnotationFile>,
    /// Said to the user when some of what was saved is not there.
    pub warning: Option<Warning>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Warning {
    /// The file is open as it is on disk, without its saved edits.
    Edits,
    /// The annotations are back, but the background picture is gone.
    Background,
}

#[derive(Debug)]
pub(super) enum OpenError {
    /// The file is still the bare original and its edits cannot be applied, so
    /// showing it would show what they hide.
    Withheld,
    Failed(EditorError),
}

/// The picture and the saved edits to put over it.
pub(super) fn open(path: &Path) -> Result<Opened, OpenError> {
    let file = image::open(path)
        .map_err(|error| OpenError::Failed(EditorError::ImageLoad(error.to_string())))?
        .to_rgba8();
    let saved = crate::annotations::load_annotations(path);
    if let Ok(None) = saved {
        return Ok(Opened {
            image: file,
            edits: None,
            warning: None,
        });
    }
    let original = crate::annotations::load_original_image(path).ok().flatten();
    let bare = original.as_ref() == Some(&file);
    if let Ok(Some(mut edits)) = saved {
        let missing_fill = matches!(
            &edits.background.style,
            crate::annotations::BackgroundStyle::Wallpaper { path } if !Path::new(path).is_file()
        );
        // An exported file already shows the background that is now missing.
        if can_apply(&edits) && !(missing_fill && original.is_some() && !bare) {
            let canvas = (edits.canvas_size.width, edits.canvas_size.height);
            let fits = |image: &RgbaImage| image.dimensions() == canvas;
            // As the GTK editor: the stored original, or the file without one.
            let image = match original {
                Some(original) if fits(&original) => Some(original),
                _ => fits(&file).then(|| file.clone()),
            };
            if let Some(image) = image {
                if missing_fill {
                    edits.background.style = crate::annotations::BackgroundStyle::None;
                }
                return Ok(Opened {
                    image,
                    edits: Some(edits),
                    warning: missing_fill.then_some(Warning::Background),
                });
            }
        }
    }
    if bare {
        return Err(OpenError::Withheld);
    }
    Ok(Opened {
        image: file,
        edits: None,
        warning: Some(Warning::Edits),
    })
}

/// Whether every saved annotation still means what it meant when written.
fn can_apply(edits: &AnnotationFile) -> bool {
    matches!(edits.version.as_str(), "1.0" | "1.1")
        && edits.annotations.iter().all(|annotation| match annotation {
            // Too weak a setting would leave the region readable.
            SerializableAnnotation::Obfuscate { method, amount, .. } => {
                *method == ObfuscateMethod::Blackout || *amount >= MIN_OBFUSCATE_AMOUNT
            }
            _ => true,
        })
}

/// Puts saved edits back on a fresh document, as the GTK editor does.
pub(super) fn apply(editor: &mut EditorState, edits: &AnnotationFile) {
    editor.apply_persisted_background(&edits.background);
    editor.static_image_transform = edits.static_image_transform.sanitized();
    editor.actions = edits
        .annotations
        .iter()
        .map(crate::annotations::serializable_to_action)
        .collect();
    editor.next_number = editor
        .actions
        .iter()
        .filter_map(|action| match action {
            AnnotationAction::Number { number, .. } => Some(*number),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    editor.rebuild_effect_layer();
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::capture::editor::io_ops::save_edited_image;
    use crate::capture::editor::types::{ObfuscateMethod, Rect};
    use crate::capture::editor::window::events::output::persist_image_session;
    use crate::recording::editor::model::MotionState;
    use rune::{AppSpec, Env, Runtime};
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    const SECRET: [u8; 4] = [220, 30, 30, 255];
    const HIDDEN: Rect = Rect {
        x: 20,
        y: 20,
        width: 24,
        height: 16,
    };

    /// A capture of its own, whose saved edits are removed with it.
    struct Capture {
        folder: PathBuf,
        path: PathBuf,
    }

    impl Capture {
        fn new(name: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let folder = std::env::temp_dir().join(format!(
                "apexshot-rune-session-{name}-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join("capture.png");
            RgbaImage::from_fn(96, 64, |x, y| {
                let (dx, dy) = (x as i32 - HIDDEN.x, y as i32 - HIDDEN.y);
                if (0..HIDDEN.width).contains(&dx) && (0..HIDDEN.height).contains(&dy) {
                    image::Rgba(SECRET)
                } else {
                    image::Rgba([240, 240, 240, 255])
                }
            })
            .save(&path)
            .unwrap();
            Self { folder, path }
        }

        /// The document as it is once the secret has been blacked out.
        fn redacted(&self) -> EditorState {
            let mut editor = EditorState::new(image::open(&self.path).unwrap().to_rgba8());
            editor.actions.push(AnnotationAction::Obfuscate {
                rect: HIDDEN,
                method: ObfuscateMethod::Blackout,
                amount: 13.0,
            });
            editor.rebuild_effect_layer();
            editor
        }

        fn sidecar(&self) -> PathBuf {
            let hash = Sha256::digest(self.path.to_string_lossy().as_bytes());
            dirs::data_local_dir()
                .unwrap()
                .join("apexshot/annotations")
                .join(format!("{hash:x}.json"))
        }

        fn rewrite_sidecar(&self, from: &str, to: &str) {
            let json = std::fs::read_to_string(self.sidecar()).unwrap();
            assert!(json.contains(from), "{json}");
            std::fs::write(self.sidecar(), json.replace(from, to)).unwrap();
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            let _ = crate::annotations::delete_annotations(&self.path);
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn pixel_in_secret(image: &RgbaImage) -> [u8; 4] {
        image
            .get_pixel((HIDDEN.x + 8) as u32, (HIDDEN.y + 8) as u32)
            .0
    }

    /// The editor on `capture` as it runs, without a window.
    fn running(capture: &Capture) -> Runtime<RuneImageEditorState> {
        let state = RuneImageEditorState::load(Some(capture.path.clone())).unwrap();
        let spec = AppSpec {
            poll: Some(poll),
            on_key: Some(on_key),
            ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
        };
        let mut rt = saving_on_close(App::new(spec).with_state(state))
            .headless_runtime((DEFAULT_WIDTH, DEFAULT_HEIGHT), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn black_out(s: &mut RuneImageEditorState) {
        let editor = s.editor.as_mut().unwrap();
        editor.push_action(AnnotationAction::Obfuscate {
            rect: HIDDEN,
            method: ObfuscateMethod::Blackout,
            amount: 13.0,
        });
        editor.rebuild_effect_layer();
    }

    fn saved_actions(path: &Path) -> usize {
        crate::annotations::load_annotations(path)
            .unwrap()
            .map_or(0, |saved| saved.annotations.len())
    }

    fn export(s: &mut RuneImageEditorState, destination: &Path) {
        let access = crate::studio_entitlement::studio_access(Default::default());
        s.save_export(
            destination.to_path_buf(),
            SourceUpscale::Off,
            access,
            false,
            &mut rune::Tx::default(),
        );
    }

    #[test]
    fn a_redaction_survives_export_reopen_and_export() {
        let capture = Capture::new("redaction");
        let mut state = RuneImageEditorState::load(Some(capture.path.clone())).unwrap();
        black_out(&mut state);
        let first = state.editor.as_ref().unwrap().actions.clone();
        // Exported over the capture itself: only the stored original has the secret.
        export(&mut state, &capture.path);

        let reopened = load_editor_state(&capture.path).unwrap();
        assert_eq!(reopened.warning, None);
        assert_eq!(reopened.editor.actions, first);
        // Re-editable: the original is back, under its redaction.
        assert_eq!(pixel_in_secret(&reopened.editor.base_image), SECRET);
        assert_eq!(
            pixel_in_secret(&reopened.editor.working_image),
            [0, 0, 0, 255]
        );

        let second = capture.folder.join("second.png");
        let mut state = RuneImageEditorState::load(Some(capture.path.clone())).unwrap();
        export(&mut state, &second);
        let exported = image::open(&second).unwrap().to_rgba8();
        assert_eq!(pixel_in_secret(&exported), [0, 0, 0, 255]);
        assert!(exported.pixels().all(|pixel| pixel.0 != SECRET));
        // The copy is re-editable too, and stays redacted.
        let copy = load_editor_state(&second).unwrap();
        assert_eq!(copy.editor.actions, first);
        assert_eq!(pixel_in_secret(&copy.editor.working_image), [0, 0, 0, 255]);
        let _ = crate::annotations::delete_annotations(&second);
    }

    #[test]
    fn a_settled_change_is_written_without_being_asked() {
        let capture = Capture::new("autosave");
        let mut rt = running(&capture);
        rt.update(|s, _| black_out(s));
        rt.frame(0.5);
        rt.frame(1.0);
        assert!(!crate::annotations::annotations_exist(&capture.path));
        rt.frame(3.0);
        let started = std::time::Instant::now();
        while !crate::annotations::original_exists(&capture.path) {
            assert!(started.elapsed().as_secs() < 30, "nothing was written");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(saved_actions(&capture.path), 1);
    }

    #[test]
    fn closing_the_window_saves_the_document_and_its_open_text() {
        let capture = Capture::new("close");
        let mut rt = running(&capture);
        rt.update(|s, _| {
            black_out(s);
            let editor = s.editor.as_mut().unwrap();
            editor.begin_text_input(
                crate::capture::editor::types::Point { x: 4.0, y: 40.0 },
                80.0,
                40.0,
            );
            editor.insert_text_input_str("draft");
        });
        rt.request_close();
        assert_eq!(saved_actions(&capture.path), 2);
        let reopened = load_editor_state(&capture.path).unwrap();
        assert_eq!(
            pixel_in_secret(&reopened.editor.working_image),
            [0, 0, 0, 255]
        );
    }

    #[test]
    fn closing_writes_an_autosave_that_never_reached_the_disk() {
        let capture = Capture::new("queued");
        let mut editor = load_editor_state(&capture.path).unwrap().editor;
        let mut session = Session::new(&editor, None);
        editor.push_action(capture.redacted().actions.remove(0));
        // Asked for, as by an autosave whose worker has not run yet.
        session.wrote(&editor);
        locked(&session.writes()).asked += 1;
        session.save(&capture.path, &editor);
        assert_eq!(saved_actions(&capture.path), 1);
    }

    #[test]
    fn closing_an_untouched_image_writes_nothing() {
        let capture = Capture::new("untouched");
        let mut rt = running(&capture);
        rt.request_close();
        assert!(!crate::annotations::annotations_exist(&capture.path));
        assert!(!crate::annotations::original_exists(&capture.path));
    }

    #[test]
    fn a_drop_asks_before_replacing_an_edited_document() {
        let capture = Capture::new("drop");
        let other = Capture::new("dropped");
        let mut rt = running(&capture);
        rt.update(|s, _| black_out(s));
        rt.update(|s, _| s.load_dropped_paths(std::slice::from_ref(&other.path)));
        rt.frame(0.1);
        assert_eq!(rt.state.path.as_deref(), Some(capture.path.as_path()));
        assert!(rt.find("confirm-modal").is_some());
        rt.click("confirm-cancel");
        rt.frame(0.2);
        assert_eq!(rt.state.path.as_deref(), Some(capture.path.as_path()));

        rt.update(|s, _| s.load_dropped_paths(std::slice::from_ref(&other.path)));
        rt.frame(0.3);
        rt.click("confirm-primary");
        rt.frame(0.4);
        assert_eq!(rt.state.path.as_deref(), Some(other.path.as_path()));
        // Nothing was lost on the way out.
        assert_eq!(saved_actions(&capture.path), 1);
        // An untouched document is replaced without asking.
        rt.update(|s, _| s.load_dropped_paths(std::slice::from_ref(&capture.path)));
        rt.frame(0.5);
        assert!(rt.find("confirm-modal").is_none());
        assert_eq!(rt.state.path.as_deref(), Some(capture.path.as_path()));
    }

    #[test]
    fn undoing_a_restored_redaction_shows_what_the_document_now_holds() {
        let capture = Capture::new("undo-restored");
        persist_image_session(&capture.path, &capture.redacted()).unwrap();

        let mut editor = load_editor_state(&capture.path).unwrap().editor;
        assert!(editor.undo());
        assert!(editor.actions.is_empty());
        // The screen and the export must not claim a redaction that is gone.
        assert_eq!(pixel_in_secret(&editor.working_image), SECRET);
        assert!(editor.redo());
        assert_eq!(pixel_in_secret(&editor.working_image), [0, 0, 0, 255]);
    }

    #[test]
    fn edits_that_cannot_be_read_leave_the_exported_picture() {
        for (from, to) in [
            ("\"version\": \"1.1\"", "\"version\": \"9.0\""),
            ("\"type\": \"obfuscate\"", "\"type\": \"from_the_future\""),
            ("\"amount\": 13.0", "\"amount\": 0.0"),
        ] {
            let capture = Capture::new("unreadable");
            let mut first = capture.redacted();
            // Padding keeps a pixelated export apart from its original.
            first.background_padding = 8.0;
            if from.contains("amount") {
                // Only a method with a strength can be too weak.
                if let AnnotationAction::Obfuscate { method, .. } = &mut first.actions[0] {
                    *method = ObfuscateMethod::Pixelate;
                }
                first.rebuild_effect_layer();
            }
            save_edited_image(&capture.path, &first).unwrap();
            persist_image_session(&capture.path, &first).unwrap();
            capture.rewrite_sidecar(from, to);

            let reopened = load_editor_state(&capture.path).unwrap();
            assert_eq!(reopened.warning, Some(Warning::Edits), "{to}");
            assert!(reopened.editor.actions.is_empty());
            // The exported file, not the stored original it was made from.
            let exported = image::open(&capture.path).unwrap().to_rgba8();
            assert_eq!(*reopened.editor.base_image, exported);
            assert_ne!(
                exported,
                crate::annotations::load_original_image(&capture.path)
                    .unwrap()
                    .unwrap()
            );
        }
    }

    #[test]
    fn a_never_exported_capture_is_not_opened_without_its_redaction() {
        let capture = Capture::new("withheld");
        persist_image_session(&capture.path, &capture.redacted()).unwrap();
        capture.rewrite_sidecar("\"version\": \"1.1\"", "\"version\": \"9.0\"");

        assert!(matches!(
            load_editor_state(&capture.path),
            Err(OpenError::Withheld)
        ));
    }

    #[test]
    fn a_file_changed_elsewhere_opens_as_it_is_not_as_the_stored_original() {
        let capture = Capture::new("changed");
        let first = capture.redacted();
        save_edited_image(&capture.path, &first).unwrap();
        persist_image_session(&capture.path, &first).unwrap();
        RgbaImage::from_pixel(96, 64, image::Rgba([1, 2, 3, 255]))
            .save(&capture.path)
            .unwrap();

        let reopened = load_editor_state(&capture.path).unwrap();
        assert_eq!(reopened.warning, Some(Warning::Edits));
        assert!(reopened.editor.actions.is_empty());
        assert_eq!(pixel_in_secret(&reopened.editor.base_image), [1, 2, 3, 255]);
    }

    #[test]
    fn a_missing_wallpaper_does_not_take_the_redaction_with_it() {
        let capture = Capture::new("wallpaper");
        let mut first = capture.redacted();
        first.background_style = crate::capture::editor::types::BackgroundStyle::Wallpaper(
            capture.folder.join("gone.jpg"),
        );
        persist_image_session(&capture.path, &first).unwrap();

        let reopened = load_editor_state(&capture.path).unwrap();
        assert_eq!(reopened.warning, Some(Warning::Background));
        assert_eq!(reopened.editor.actions, first.actions);
        assert_eq!(
            pixel_in_secret(&reopened.editor.working_image),
            [0, 0, 0, 255]
        );
    }

    fn command(rt: &mut Runtime<RuneImageEditorState>, key: char, shift: bool) {
        rt.key(rune::KeyEvent {
            key: rune::Key::Command(key),
            mods: rune::Mods {
                cmd: true,
                shift,
                ..Default::default()
            },
        });
    }

    #[test]
    fn a_motion_project_is_saved_on_close_and_restored_on_open() {
        let capture = Capture::new("motion");
        let mut rt = running(&capture);
        rt.click("switch-motion");
        rt.frame(0.1);
        rt.click("motion-add");
        rt.update(|s, _| s.set_background_padding(40.0));
        rt.request_close();
        let project = load_project(&capture.path).expect("a Motion project");
        assert_eq!(project.segments.len(), 1);

        let mut reopened = RuneImageEditorState::load(Some(capture.path.clone())).unwrap();
        assert_eq!(reopened.motion.model().segments.len(), 1);
        assert_eq!(reopened.background_values().0, 40.0);
        // Closing it again untouched leaves the project as it was.
        reopened.save_document();
        assert_eq!(load_project(&capture.path), Some(project));
        crate::capture::editor::motion_project::delete_project(&capture.path);
    }

    #[test]
    fn an_export_over_the_capture_keeps_a_saved_custom_frame() {
        use crate::recording::editor::model::MotionFramePreset;
        let capture = Capture::new("frame");
        let mut saved = MotionState::default();
        saved.add_segment_at(0.0).unwrap();
        saved.frame.preset = MotionFramePreset::Custom;
        saved.frame.custom_width = 1000;
        saved.frame.custom_height = 900;
        persist_motion_session(&saved, &capture.path);

        let mut state = RuneImageEditorState::load(Some(capture.path.clone())).unwrap();
        black_out(&mut state);
        export(&mut state, &capture.path);
        // The export changed the file, and the project moved with it.
        let project = load_project(&capture.path).expect("a Motion project");
        assert_eq!(project.segments.len(), 1);
        let mut frame = MotionState::default();
        project.apply_to(&mut frame);
        assert_eq!(frame.frame, saved.frame);
        crate::capture::editor::motion_project::delete_project(&capture.path);
    }

    #[test]
    fn motion_edits_undo_and_redo_from_the_keyboard() {
        let capture = Capture::new("undo");
        let mut rt = running(&capture);
        rt.click("switch-motion");
        rt.frame(0.1);
        rt.frame(1.0);
        rt.click("motion-add");
        rt.frame(2.0);
        rt.update(|s, _| s.set_background_padding(40.0));
        rt.frame(3.0);
        assert_eq!(rt.state.motion.model().segments.len(), 1);

        command(&mut rt, 'z', false);
        rt.frame(3.1);
        assert_eq!(rt.state.background_values().0, 0.0);
        assert_eq!(rt.state.motion.model().segments.len(), 1);
        command(&mut rt, 'z', false);
        rt.frame(3.2);
        assert!(rt.state.motion.model().segments.is_empty());
        command(&mut rt, 'y', false);
        rt.frame(3.3);
        assert_eq!(rt.state.motion.model().segments.len(), 1);
        command(&mut rt, 'z', true);
        rt.frame(3.4);
        assert_eq!(rt.state.background_values().0, 40.0);
        // A new edit ends the redo line.
        command(&mut rt, 'z', false);
        rt.frame(4.5);
        rt.update(|s, _| s.set_background_padding(12.0));
        rt.frame(5.0);
        command(&mut rt, 'y', false);
        rt.frame(5.1);
        assert_eq!(rt.state.background_values().0, 12.0);
    }

    fn settings(overwrite: bool) -> crate::config::AppConfig {
        crate::config::AppConfig {
            annotate_overwrite_original_image: overwrite,
            ..Default::default()
        }
    }

    #[test]
    fn the_destination_follows_the_overwrite_setting_and_keeps_the_format() {
        let mut editor = EditorState::new(RgbaImage::new(4, 4));
        let source = Path::new("/nowhere/shot.jpg");

        let over = export_destination(&editor, source, &settings(true));
        assert!(!over.ask && over.path == source);

        let copy = export_destination(&editor, source, &settings(false));
        assert!(copy.ask && !copy.overwrite);
        assert_eq!(copy.path, Path::new("/nowhere/shot-edited.jpg"));

        // A transparent surround cannot be written into a JPEG.
        editor.static_image_transform.yaw = 10.0;
        let posed = export_destination(&editor, source, &settings(true));
        assert!(posed.ask && !posed.overwrite);
        assert_eq!(posed.path, Path::new("/nowhere/shot-edited.png"));
    }

    #[test]
    fn a_failed_export_leaves_the_existing_file_alone() {
        let capture = Capture::new("atomic");
        let existing = capture.folder.join("keep.unknown");
        std::fs::write(&existing, b"precious").unwrap();
        let editor = capture.redacted();
        assert!(write_export(&editor, &existing).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"precious");
        // Only the capture and that file: no partial left behind.
        assert_eq!(std::fs::read_dir(&capture.folder).unwrap().count(), 2);

        for name in ["out.jpg", "out.webp", "out.png"] {
            let path = capture.folder.join(name);
            write_export(&editor, &path).unwrap();
            let format = image::io::Reader::open(&path)
                .unwrap()
                .with_guessed_format()
                .unwrap()
                .format();
            assert_eq!(format, image::ImageFormat::from_path(&path).ok(), "{name}");
        }
    }

    #[test]
    fn close_after_export_closes_only_once_the_file_and_its_record_are_written() {
        let capture = Capture::new("closing");
        let mut rt = running(&capture);
        rt.update(|s, _| black_out(s));
        let destination = capture.folder.join("closed.png");
        let access = crate::studio_entitlement::studio_access(Default::default());
        rt.update(|s, tx| s.save_export(destination.clone(), SourceUpscale::Off, access, true, tx));
        assert_eq!(rt.take_shell_request(), Some(rune::Shell::Close));
        assert_eq!(saved_actions(&destination), 1);
        assert!(rt.state.modals.current().is_none());
        let _ = crate::annotations::delete_annotations(&destination);
    }

    #[test]
    fn background_and_frame_changes_are_undo_steps() {
        let capture = Capture::new("look");
        let mut rt = running(&capture);
        // A change is seen on the next frame, which advances the clock by its argument.
        rt.frame(1.0);
        // One drag: two quick changes share a step.
        rt.update(|s, _| s.set_background_padding(20.0));
        rt.frame(0.1);
        rt.update(|s, _| s.set_background_padding(40.0));
        rt.frame(0.1);
        rt.frame(1.0);
        rt.update(|s, _| black_out(s));
        rt.frame(1.0);
        rt.update(|s, _| s.set_frame_style(FrameStyle::Retro));
        rt.frame(1.0);
        rt.update(|s, _| s.set_shadow_preset(MotionSceneShadowPreset::Spread));
        rt.frame(1.0);

        let look = |s: &RuneImageEditorState| {
            let editor = s.editor.as_ref().unwrap();
            (
                editor.background_padding,
                editor.frame_style,
                editor.scene_shadow.preset,
                editor.actions.len(),
            )
        };
        let none = MotionSceneShadowPreset::None;
        let spread = MotionSceneShadowPreset::Spread;
        let press = |rt: &mut Runtime<RuneImageEditorState>, key| {
            command(rt, key, false);
            rt.frame(1.0);
            look(&rt.state)
        };
        assert_eq!(press(&mut rt, 'z'), (40.0, FrameStyle::Retro, none, 1));
        assert_eq!(press(&mut rt, 'z'), (40.0, FrameStyle::Default, none, 1));
        assert_eq!(press(&mut rt, 'z'), (40.0, FrameStyle::Default, none, 0));
        assert_eq!(press(&mut rt, 'z'), (0.0, FrameStyle::Default, none, 0));
        assert_eq!(press(&mut rt, 'y'), (40.0, FrameStyle::Default, none, 0));
        assert_eq!(press(&mut rt, 'y'), (40.0, FrameStyle::Default, none, 1));
        assert_eq!(press(&mut rt, 'y'), (40.0, FrameStyle::Retro, none, 1));
        assert_eq!(press(&mut rt, 'y'), (40.0, FrameStyle::Retro, spread, 1));
    }
}
