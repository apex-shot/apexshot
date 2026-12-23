//! Bake the camera layer into a finished export.
//!
//! The shared ffmpeg graph draws the screen, background, cursor and
//! redactions. The camera layouts need per-frame compositing (rounded bubbles,
//! split panes, cutouts and their shadows), so this pass decodes the finished
//! video, composites the camera through the shared layout renderer, and
//! re-encodes with the original audio copied through.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::{anyhow, Result};

use super::camera_time::TimeMapping;
use super::model::VideoEditState;
use super::webcam::{self, StageShape, WebcamExport};

static EXPORT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn cancellation_requested(cancellation: Option<&AtomicBool>) -> bool {
    cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
}

/// Composite the state's camera layer onto `video` in place. Returns whether
/// the pass changed the file.
pub(super) fn apply(
    state: &VideoEditState,
    video: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<bool> {
    let Some(webcam) = webcam::export_for_state(state) else {
        return Ok(false);
    };
    if cancellation_requested(cancellation) {
        anyhow::bail!("export cancelled");
    }
    let metadata = super::ffmpeg::probe_metadata(video)?;
    let width = metadata.width.max(2) & !1;
    let height = metadata.height.max(2) & !1;
    if width == 0 || height == 0 || metadata.duration_seconds <= 0.0 {
        return Ok(false);
    }
    let fps = state.metadata.export_frame_rate();
    let total_frames = (metadata.duration_seconds * fps).round().max(1.0) as u64;
    let temp = video.with_extension(format!(
        "webcam-{}-{}.mp4",
        std::process::id(),
        EXPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let settings = state.export_settings.sanitized();
    let encoder = super::ffmpeg::export_encoder(state);
    let video_args = super::ffmpeg::export_video_args_sized(
        encoder,
        settings.effective_codec(),
        settings.crf_or(state.quality.crf()),
        (width, height),
        fps,
    );
    let hw_input = encoder
        .map(super::hardware_encode::hardware_input_args)
        .unwrap_or_default();
    let upload = super::hardware_encode::hardware_upload_suffix(encoder);

    let result = render_pass(
        state,
        &webcam,
        video,
        &temp,
        (width, height),
        fps,
        total_frames,
        &video_args,
        &hw_input,
        upload,
        cancellation,
    );
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    if cancellation_requested(cancellation) {
        let _ = std::fs::remove_file(&temp);
        anyhow::bail!("export cancelled");
    }
    std::fs::rename(&temp, video).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        anyhow!("could not replace the export with the camera layer: {error}")
    })?;
    Ok(true)
}

struct Decoder {
    child: Child,
    stdout: ChildStdout,
}

impl Decoder {
    fn open(input: &Path, width: u32, height: u32) -> Result<Self> {
        let mut child = super::ffmpeg::ffmpeg_command()
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(input)
            .args([
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-fps_mode",
                "passthrough",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| anyhow!("could not start the export decoder: {error}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("the export decoder has no output"))?;
        let _ = (width, height);
        Ok(Self { child, stdout })
    }
}

struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Encoder {
    #[allow(clippy::too_many_arguments)]
    fn open(
        output: &Path,
        audio_source: &Path,
        width: u32,
        height: u32,
        fps: f64,
        video_args: &[String],
        hw_input: &[String],
        upload: Option<&str>,
    ) -> Result<Self> {
        let mut command = super::ffmpeg::ffmpeg_command();
        command.args(["-y", "-hide_banner", "-loglevel", "error", "-nostdin"]);
        command.args(hw_input);
        command.args([
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            &format!("{fps:.6}"),
            "-i",
            "pipe:0",
            "-i",
        ]);
        command.arg(audio_source);
        command.args(["-map", "0:v:0", "-map", "1:a?"]);
        if let Some(filter) = upload {
            command.args(["-vf", filter]);
        }
        command.args(video_args);
        command.args(["-c:a", "copy", "-movflags", "+faststart"]);
        command.arg(output);
        let mut child = command
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| anyhow!("could not start the export encoder: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("the export encoder has no input"))?;
        Ok(Self {
            child,
            stdin: Some(stdin),
        })
    }

    fn finish(mut self) -> Result<()> {
        drop(self.stdin.take());
        let status = self
            .child
            .wait()
            .map_err(|error| anyhow!("could not wait for the export encoder: {error}"))?;
        if !status.success() {
            anyhow::bail!("the camera-layer export encoder failed");
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn render_pass(
    state: &VideoEditState,
    webcam_export: &WebcamExport,
    input: &Path,
    output: &Path,
    size: (u32, u32),
    fps: f64,
    total_frames: u64,
    video_args: &[String],
    hw_input: &[String],
    upload: Option<&str>,
    cancellation: Option<&AtomicBool>,
) -> Result<()> {
    let (width, height) = size;
    let frame_len = width as usize * height as usize * 4;
    let mut decoder = Decoder::open(input, width, height)?;
    let mut encoder = Encoder::open(
        output, input, width, height, fps, video_args, hw_input, upload,
    )?;
    let stdout = &mut encoder.stdin.as_mut().expect("encoder stdin");
    let mapping = TimeMapping::from_state(state);
    let screen_aspect =
        f64::from(state.metadata.width.max(1)) / f64::from(state.metadata.height.max(1));
    let video_aspect = f64::from(width) / f64::from(height);
    let camera_aspect = f64::from(webcam_export.source_size.0.max(1))
        / f64::from(webcam_export.source_size.1.max(1));
    let camera_size = webcam::camera_decode_size(webcam_export.source_size, size);
    let mut cutout: Option<super::cutout::CutoutProcessor> = None;
    let mut reader: Option<webcam::TrackReader> = None;
    let mut reader_time = 0.0;
    let mut previous_camera: Option<(Vec<u8>, (u32, u32))> = None;
    let mut pixels = vec![0u8; frame_len];

    let render_result = (|| -> Result<()> {
        for index in 0..total_frames {
            if cancellation_requested(cancellation) {
                anyhow::bail!("export cancelled");
            }
            if decoder.stdout.read_exact(&mut pixels).is_err() {
                break;
            }
            let composition = index as f64 / fps;
            let source_time = mapping
                .source_at(composition)
                .unwrap_or(state.trim_start_seconds + composition);
            let zoom_shrink = webcam::zoom_shrink_at(
                &state.zoom_clips,
                composition,
                state.zoom_camera.lead_in_seconds(),
            );
            let frame = webcam_export.layouts.frame_at_staged(
                composition,
                webcam_export.settings,
                StageShape {
                    aspect: video_aspect,
                    screen_aspect,
                    split_gap: webcam_export.split_gap,
                    pane_radius: webcam_export.pane_radius,
                    split_rest: 0.0,
                    canvas: webcam::Rect::full(),
                },
                camera_aspect,
                zoom_shrink,
            );
            let frame = webcam::hide_for_silence(
                frame,
                webcam::silence_hide_at(
                    &webcam_export.silence,
                    source_time,
                    webcam_export.settings.hide_during_silence,
                ),
            );
            let mut camera_frame: Option<(Vec<u8>, (u32, u32))> = None;
            if frame.camera_alpha > 0.0 {
                let target = webcam_export
                    .track_at(source_time)
                    .clamp(0.0, webcam_export.last_frame.max(0.0));
                let needs_reader = reader.is_none()
                    || target < reader_time - 0.35 / fps
                    || (target - reader_time) > 0.35 / fps;
                if needs_reader {
                    reader = None;
                    let remaining = total_frames.saturating_sub(index) as f64 / fps;
                    reader = webcam::TrackReader::open(
                        &webcam_export.path,
                        target,
                        remaining,
                        fps,
                        camera_size,
                        1.0,
                        0.0,
                    );
                    reader_time = target;
                }
                if let Some(active) = reader.as_mut() {
                    if let Some((pixels, size)) = active.next_frame() {
                        camera_frame = Some((pixels.to_vec(), size));
                    }
                }
                if camera_frame.is_none() {
                    camera_frame = previous_camera.clone();
                }
                reader_time += 1.0 / fps;
            }
            if let Some(decoded) = camera_frame.as_ref() {
                previous_camera = Some(decoded.clone());
            }
            if let Some((camera_pixels, camera_decoded_size)) = camera_frame.as_ref() {
                let mut mask = if frame.cutout > 1e-3 {
                    if cutout.is_none() {
                        cutout = super::cutout::CutoutProcessor::new().ok();
                    }
                    cutout
                        .as_mut()
                        .and_then(|processor| {
                            processor.matte(camera_pixels, *camera_decoded_size).ok()
                        })
                        .map(|mut mask| {
                            webcam::refine_matte(
                                &mut mask,
                                *camera_decoded_size,
                                webcam_export.layouts.cutout_softness,
                                webcam_export.layouts.cutout_inset
                                    * f64::from(camera_decoded_size.0)
                                    / f64::from(webcam_export.source_size.0.max(1)),
                            );
                            mask
                        })
                } else {
                    None
                };
                let strength = webcam::camera_blur_strength(
                    state.zoom_camera.motion_blur,
                    fps,
                    frame.camera_alpha,
                );
                if strength > 0.0 {
                    let span = strength / fps;
                    let layout_at = |time: f64| {
                        let shrink = webcam::zoom_shrink_at(
                            &state.zoom_clips,
                            time,
                            state.zoom_camera.lead_in_seconds(),
                        );
                        let frame = webcam_export.layouts.frame_at_staged(
                            time,
                            webcam_export.settings,
                            StageShape {
                                aspect: video_aspect,
                                screen_aspect,
                                split_gap: webcam_export.split_gap,
                                pane_radius: webcam_export.pane_radius,
                                split_rest: 0.0,
                                canvas: webcam::Rect::full(),
                            },
                            camera_aspect,
                            shrink,
                        );
                        webcam::hide_for_silence(
                            frame,
                            webcam::silence_hide_at(
                                &webcam_export.silence,
                                source_time,
                                webcam_export.settings.hide_during_silence,
                            ),
                        )
                    };
                    let before = layout_at((composition - span).max(0.0));
                    let count = webcam::trail_sample_count(frame, before, size);
                    if count > 1 {
                        let frames: Vec<_> = (0..count)
                            .map(|sample| {
                                let back = span * (count - 1 - sample) as f64 / (count - 1) as f64;
                                layout_at((composition - back).max(0.0))
                            })
                            .collect();
                        let _ = webcam::composite_layout_trail_into(
                            &mut pixels,
                            size,
                            &frames,
                            camera_pixels,
                            *camera_decoded_size,
                            mask.as_deref(),
                        );
                    } else {
                        let _ = webcam::composite_layout_into(
                            &mut pixels,
                            size,
                            frame,
                            camera_pixels,
                            *camera_decoded_size,
                            mask.as_deref(),
                        );
                    }
                } else {
                    let _ = webcam::composite_layout_into(
                        &mut pixels,
                        size,
                        frame,
                        camera_pixels,
                        *camera_decoded_size,
                        mask.as_deref(),
                    );
                }
                mask = None;
            }
            stdout
                .write_all(&pixels)
                .map_err(|error| anyhow!("the camera-layer export encoder closed: {error}"))?;
        }
        Ok(())
    })();
    drop(encoder.stdin.take());
    let _ = decoder.child.kill();
    let _ = decoder.child.wait();
    if let Err(error) = render_result {
        let _ = encoder.child.kill();
        let _ = encoder.child.wait();
        return Err(error);
    }
    encoder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::VideoMetadata;

    fn make_video(path: &Path, colour: &str, seconds: f64) {
        let status = super::super::ffmpeg::ffmpeg_command()
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(format!("color=c={colour}:s=320x180:r=30:d={seconds}"))
            .args(["-pix_fmt", "yuv420p", "-c:v", "libx264"])
            .arg(path)
            .status()
            .expect("ffmpeg starts");
        assert!(status.success(), "ffmpeg creates the test clip");
    }

    fn first_frame_rgb(path: &Path) -> Vec<u8> {
        let output = super::super::ffmpeg::ffmpeg_command()
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .expect("ffmpeg decodes the frame");
        assert!(output.status.success());
        output.stdout
    }

    #[test]
    fn the_export_pass_bakes_the_camera_bubble_onto_the_finished_video() {
        if super::super::ffmpeg::ffmpeg_command()
            .arg("-version")
            .output()
            .is_err()
            || super::super::hardware_encode::software_h264_encoder().is_none()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "apexshot-webcam-export-{}-{}",
            std::process::id(),
            EXPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let screen = dir.join("screen.mp4");
        let camera = dir.join("camera.mp4");
        make_video(&screen, "red", 1.0);
        make_video(&camera, "green", 1.0);
        let mut state = VideoEditState::new(VideoMetadata {
            path: screen.clone(),
            duration_seconds: 1.0,
            width: 320,
            height: 180,
            file_size_bytes: std::fs::metadata(&screen).unwrap().len(),
            has_audio: false,
            frame_rate: 30.0,
        });
        state.trim_end_seconds = 1.0;
        state.webcam_clip = Some(camera);
        state.webcam_settings = Some(webcam::LayerSettings {
            x: 0.6,
            y: 0.4,
            w: 0.3,
            h: 0.4,
            radius: 0.2,
            ..webcam::LayerSettings::default()
        });
        state.webcam_layouts = Some(webcam::LayoutSettings::default());
        let changed = apply(&state, &screen, None).expect("webcam export pass succeeds");
        assert!(changed);
        let pixels = first_frame_rgb(&screen);
        assert_eq!(pixels.len(), 320 * 180 * 3);
        let sample = |x: usize, y: usize| {
            let offset = (y * 320 + x) * 3;
            [pixels[offset], pixels[offset + 1], pixels[offset + 2]]
        };
        let corner = sample(20, 20);
        assert!(
            corner[0] > 140 && corner[1] < 100,
            "screen stays red: {corner:?}"
        );
        let bubble = sample(240, 108);
        assert!(
            bubble[1] > 100 && bubble[0] < 120,
            "camera lands green: {bubble:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
