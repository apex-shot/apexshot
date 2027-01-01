//! Motion mode's video: the MP4 export and the frames played on the canvas,
//! both drawn by the GTK editor's renderer from the still's look and the
//! timeline.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cairo::{Context, Format, ImageSurface};
use image::RgbaImage;
use rune::{FileDialogOptions, Tx};

use super::State;
use crate::capture::editor::render::{cairo_argb_to_rgba_image, rgba_image_to_surface};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::upscale::SourceUpscale;
use crate::capture::editor::window::background_panel::sync_static_appearance_to_motion;
use crate::capture::editor::window::events::output::{
    motion_export_suggestion, with_mp4_extension,
};
use crate::capture::editor::window::motion_render::{
    draw_motion_backdrop, draw_motion_foreground, export_motion_card_mp4,
    load_motion_background_surface, motion_canvas, same_held_pose,
};
use crate::recording::editor::model::{MotionBackgroundFillType, MotionState};
use crate::studio_entitlement::StudioAccess;

/// The timeline wearing the still's background, frame and watermark.
pub(in crate::capture::editor::rune_image_editor) fn project(
    editor: &EditorState,
    model: &MotionState,
) -> MotionState {
    let mut motion = model.clone();
    sync_static_appearance_to_motion(
        editor,
        &mut motion.appearance,
        &mut motion.frame,
        &mut motion.scene_shadow,
    );
    motion.watermark = editor.watermark.clone();
    motion
}

/// Writes the MP4. `editor` is a full-size copy of the still.
pub(in crate::capture::editor::rune_image_editor) fn write(
    mut editor: EditorState,
    model: &MotionState,
    scale: SourceUpscale,
    prefers_dark: bool,
    destination: &Path,
) -> Result<PathBuf, String> {
    editor.source_upscale = scale;
    let motion = project(&editor, model);
    let card = editor
        .to_motion_export_card()
        .map_err(|error| error.to_string())?;
    replacing(destination, |partial| {
        export_motion_card_mp4(
            &card,
            f64::from(scale.factor()),
            &motion,
            prefers_dark,
            partial,
        )
        .map(drop)
    })?;
    Ok(destination.to_path_buf())
}

/// Lets `write` fill a file beside `destination` and moves it into place, so a
/// failed encode leaves any existing video as it was.
fn replacing(
    destination: &Path,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let partial = destination.with_file_name(format!(
        ".apexshot-export-{}-{stamp}.mp4",
        std::process::id()
    ));
    let written = write(&partial)
        .and_then(|()| std::fs::rename(&partial, destination).map_err(|error| error.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

impl State {
    /// The video this still would export now; None outside Motion.
    pub(in crate::capture::editor::rune_image_editor) fn video_project(
        &self,
    ) -> Option<MotionState> {
        let editor = self.editor.as_ref()?;
        self.motion
            .active()
            .then(|| project(editor, &self.motion.model))
    }

    /// Asks where the MP4 goes.
    pub(in crate::capture::editor::rune_image_editor) fn choose_video(
        &mut self,
        scale: SourceUpscale,
        access: StudioAccess,
        tx: &mut Tx,
    ) {
        let suggestion =
            motion_export_suggestion(self.path.as_deref().unwrap_or(Path::new("ApexShot")));
        let options = FileDialogOptions {
            title: crate::i18n::t("Export Motion video"),
            directory: suggestion.parent().map(Path::to_path_buf),
            file_name: suggestion
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            confirm_label: Some(crate::i18n::t("Export")),
            ..FileDialogOptions::default()
        }
        .filter("MP4 video", &["mp4"]);
        tx.save_file(options, move |s: &mut State, result, _: &mut Tx| {
            if let Ok(Some(path)) = result {
                s.save_video(with_mp4_extension(path), scale, access);
            }
        });
    }

    /// Encodes on a thread; the result card reports back.
    fn save_video(&mut self, destination: PathBuf, scale: SourceUpscale, access: StudioAccess) {
        let (Some(editor), Some(motion)) = (&self.editor, self.video_project()) else {
            return;
        };
        let close = crate::config::load_config()
            .sanitized()
            .annotate_close_after_export;
        let snapshot = editor.export_snapshot();
        // Taken now, so the record matches what the video was made from.
        let record = editor.export_snapshot();
        let source = self.path.clone();
        // The video leaves the still as it is, so only its annotations are
        // written; the Motion project is saved when the window closes.
        let writes = self
            .session
            .as_ref()
            .map(super::super::session::Session::writes)
            .unwrap_or_default();
        let session_record = super::super::session::Record {
            writes,
            motion: None,
        };
        let prefers_dark = self.forced_dark.unwrap_or(true);
        let (reports, waker) = (self.reports.send.clone(), self.waker.clone());
        let exporting = self.exporting.clone();
        super::super::set_exporting(&exporting, true);
        std::thread::spawn(move || {
            let report = match write(snapshot(), &motion, scale, prefers_dark, &destination) {
                Ok(path) => {
                    let remaining = crate::studio_entitlement::finish_trial_export(access);
                    let mut config = crate::config::load_config();
                    if config.remember_video_export_dir(&path) {
                        let _ = crate::config::save_config(&config);
                    }
                    let mut close = close;
                    if let Some(source) = &source {
                        if let Err(error) = super::super::session::persist_export(
                            &session_record,
                            source,
                            source,
                            &record(),
                        ) {
                            close = false;
                            super::super::session_not_saved(&error.to_string());
                        }
                    }
                    super::super::Report::Exported(super::super::Exported {
                        path,
                        remaining,
                        close,
                        video: true,
                    })
                }
                Err(error) => {
                    super::super::export_failed(&error);
                    super::super::Report::Done
                }
            };
            // Free the button before the report that redraws it arrives.
            super::super::set_exporting(&exporting, false);
            let _ = reports.send(report);
            if let Some(waker) = waker {
                waker();
            }
        });
    }
}

/// Draws played frames, keeping what does not change between them.
#[derive(Default)]
pub(in crate::capture::editor::rune_image_editor) struct Player {
    card: Option<(u32, ImageSurface)>,
    backdrop: Option<(String, ImageSurface)>,
    images: HashMap<String, Option<ImageSurface>>,
    shown: Option<(u32, MotionState, f64)>,
}

impl Player {
    pub(in crate::capture::editor::rune_image_editor) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Forget what is on screen, so the next frame is drawn whatever it is.
    pub(in crate::capture::editor::rune_image_editor) fn invalidate(&mut self) {
        self.shown = None;
    }

    fn image(&mut self, path: Option<&str>) -> Option<ImageSurface> {
        let path = path?;
        self.images
            .entry(path.to_owned())
            .or_insert_with(|| load_motion_background_surface(path))
            .clone()
    }

    /// The frame at the project's playhead, at most `edge` pixels long, with
    /// the size it stands for. `editor` is the preview copy of the still, its
    /// source shrunk by `scale`. None when the screen already shows it.
    pub(in crate::capture::editor::rune_image_editor) fn frame(
        &mut self,
        editor: &EditorState,
        scale: f64,
        edge: u32,
        motion: &MotionState,
    ) -> Option<(RgbaImage, f64, f64)> {
        let time = motion.playhead;
        let mut key = motion.clone();
        key.playhead = 0.0;
        if self.shown.as_ref().is_some_and(|(last_edge, last, at)| {
            *last_edge == edge && *last == key && same_held_pose(motion, *at, time)
        }) {
            return None;
        }
        let (source_w, source_h) = editor.working_image.dimensions();
        let canvas = motion_canvas(
            f64::from(source_w) / scale,
            f64::from(source_h) / scale,
            &motion.appearance,
            &motion.frame,
        );
        let stands_for = (canvas.canvas_width * scale, canvas.canvas_height * scale);
        let fit = (f64::from(edge) / stands_for.0.max(stands_for.1)).min(1.0);
        let width = (stands_for.0 * fit).round().max(1.0) as i32;
        let height = (stands_for.1 * fit).round().max(1.0) as i32;
        if self.card.as_ref().is_none_or(|(built, _)| *built != edge) {
            let card = editor.to_motion_card_image().ok()?;
            self.card = Some((edge, rgba_image_to_surface(&card)?));
        }

        let appearance = &motion.appearance;
        let fill = &appearance.background_fill_type;
        // An unset fill stays clear on screen, over the canvas checks.
        let backdrop = if *fill == MotionBackgroundFillType::None {
            None
        } else {
            let name = format!("{appearance:?} {width}x{height}");
            if self
                .backdrop
                .as_ref()
                .is_none_or(|(built, _)| *built != name)
            {
                let picture = self.image(match fill {
                    MotionBackgroundFillType::Wallpaper => {
                        appearance.wallpaper_image_name.as_deref()
                    }
                    MotionBackgroundFillType::Image => {
                        appearance.custom_background_image.as_deref()
                    }
                    _ => None,
                });
                let surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
                draw_motion_backdrop(
                    &Context::new(&surface).ok()?,
                    width,
                    height,
                    motion,
                    picture.as_ref(),
                    false,
                    true,
                    None,
                    1.0,
                );
                self.backdrop = Some((name, surface));
            }
            self.backdrop.as_ref().map(|(_, surface)| surface.clone())
        };
        let watermark = self.image(
            motion
                .watermark
                .image_file_name
                .as_deref()
                .filter(|_| motion.watermark.enabled && motion.watermark.mode.uses_image()),
        );

        let mut surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
        {
            let context = Context::new(&surface).ok()?;
            if let Some(backdrop) = &backdrop {
                context.set_source_surface(backdrop, 0.0, 0.0).ok()?;
                context.paint().ok()?;
            }
            draw_motion_foreground(
                &context,
                width,
                height,
                &self.card.as_ref()?.1,
                motion,
                watermark.as_ref(),
                time,
                false,
                true,
                scale,
                1.0,
                None,
            );
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().ok()?;
        let image = cairo_argb_to_rgba_image(width as u32, height as u32, stride, data.as_ref());
        self.shown = Some((edge, key, time));
        Some((image, stands_for.0, stands_for.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::types::{BackgroundStyle, DrawColor};

    fn still() -> EditorState {
        let mut editor = EditorState::new(RgbaImage::from_pixel(
            160,
            100,
            image::Rgba([40, 90, 200, 255]),
        ));
        editor.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 1.0, 0.0, 1.0));
        editor.background_padding = 40.0;
        editor
    }

    #[test]
    fn a_played_frame_wears_the_stills_look_and_holds_when_nothing_moves() {
        let editor = still();
        let mut model = MotionState::default();
        model.add_segment_at(0.0).unwrap();
        let mut motion = project(&editor, &model);
        motion.playhead = 5.0;
        let mut player = Player::default();
        let (image, width, height) = player.frame(&editor, 1.0, 2048, &motion).unwrap();
        assert_eq!(
            (image.width(), image.height()),
            (width as u32, height as u32)
        );
        let corner = image.get_pixel(1, 1);
        assert_eq!(&corner.0, &[0, 255, 0, 255], "the green fill");
        let middle = image.get_pixel(image.width() / 2, image.height() / 2);
        assert_eq!(&middle.0[..3], &[40, 90, 200], "the card");
        motion.playhead = 6.0;
        assert!(player.frame(&editor, 1.0, 2048, &motion).is_none());
        player.invalidate();
        assert!(player.frame(&editor, 1.0, 2048, &motion).is_some());
    }

    #[test]
    fn the_export_writes_a_video_of_the_timeline() {
        let folder =
            std::env::temp_dir().join(format!("apexshot-rune-video-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut model = MotionState::default();
        model.duration = 1.0;
        model.add_segment_at(0.0);
        let written = write(
            still(),
            &model,
            SourceUpscale::Off,
            true,
            &folder.join("still.mp4"),
        );
        // A build without a Studio licence or a trial cannot export.
        let Ok(path) = written else {
            assert!(
                crate::studio_entitlement::ensure_export_allowed(
                    crate::studio_entitlement::capabilities_for_motion_export()
                )
                .is_err(),
                "{written:?}"
            );
            return;
        };
        let meta = crate::recording::editor::ffmpeg::probe_metadata(&path).unwrap();
        assert_eq!((meta.duration_seconds * 10.0).round(), 10.0);
        assert!(meta.width >= 640 && meta.height >= 360);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
