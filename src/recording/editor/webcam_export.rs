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
use std::sync::mpsc::{channel, sync_channel};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use rayon::prelude::*;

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

/// Screen pixels composited side by side, at most.
const BATCH_BYTES: usize = 192 * 1024 * 1024;
/// Batches between the decoders and the encoder: one each being read,
/// composited and written.
const BATCHES_IN_FLIGHT: usize = 3;

/// One output frame on its way from the decoders to the encoder. Jobs are
/// reused, so their buffers are allocated once.
#[derive(Default)]
struct Job {
    screen: Vec<u8>,
    camera: Vec<u8>,
    camera_size: (u32, u32),
    /// The camera's place on this frame, oldest motion blur sample first;
    /// empty when the frame shows no camera.
    layouts: Vec<webcam::LayoutFrame>,
}

#[derive(Default)]
struct Batch {
    jobs: Vec<Job>,
    len: usize,
}

/// The camera track read forward in step with the output, so its decoder is
/// reopened only when the track position jumps.
#[derive(Default)]
struct CameraFeed {
    reader: Option<webcam::TrackReader>,
    /// Track time of the frame the reader yields next.
    next: f64,
    frame: Vec<u8>,
    size: (u32, u32),
}

impl CameraFeed {
    /// Bring `frame` to the track instant `target`.
    fn advance(&mut self, export: &WebcamExport, target: f64, fps: f64, size: (u32, u32)) {
        let scale = export.time_scale();
        let step = 1.0 / (scale * fps);
        let ahead = (target - self.next) / step;
        // Behind by a frame is a held first or last frame; up to a second ahead
        // is quicker to read through than to seek.
        if self.reader.is_none() || ahead < -1.5 || ahead > fps {
            let seconds = (export.track_seconds - target).max(0.0) * scale + 1.0;
            self.reader =
                webcam::TrackReader::open(&export.path, target, seconds, fps, size, scale, 0.0);
            self.next = target;
        }
        let Some(reader) = self.reader.as_mut() else {
            return;
        };
        while self.next <= target + step * 0.5 {
            if let Some((pixels, size)) = reader.next_frame() {
                self.frame.clear();
                self.frame.extend_from_slice(pixels);
                self.size = size;
            }
            self.next += step;
        }
    }
}

/// Draw one job's camera over its screen.
fn composite(
    job: &mut Job,
    size: (u32, u32),
    export: &WebcamExport,
    cutouts: &Mutex<Vec<super::cutout::CutoutProcessor>>,
) {
    let Some(now) = job.layouts.last() else {
        return;
    };
    let mask = (now.cutout > 1e-3)
        .then(|| {
            let idle = cutouts.lock().ok()?.pop();
            let mut processor = idle.or_else(|| super::cutout::CutoutProcessor::new().ok())?;
            let mask = processor.matte(&job.camera, job.camera_size).ok();
            cutouts.lock().ok()?.push(processor);
            mask
        })
        .flatten()
        .map(|mut mask| {
            webcam::refine_matte(
                &mut mask,
                job.camera_size,
                export.layouts.cutout_softness,
                export.layouts.cutout_inset * f64::from(job.camera_size.0)
                    / f64::from(export.source_size.0.max(1)),
            );
            mask
        });
    let _ = webcam::composite_layout_trail_into(
        &mut job.screen,
        size,
        &job.layouts,
        &job.camera,
        job.camera_size,
        mask.as_deref(),
    );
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
    let mut stdin = encoder.stdin.take().expect("encoder stdin");
    let mapping = TimeMapping::from_state(state);
    let screen_aspect =
        f64::from(state.metadata.width.max(1)) / f64::from(state.metadata.height.max(1));
    let video_aspect = f64::from(width) / f64::from(height);
    let camera_aspect = f64::from(webcam_export.source_size.0.max(1))
        / f64::from(webcam_export.source_size.1.max(1));
    let camera_size = webcam::camera_decode_size(webcam_export.source_size, size);
    let layout_at = |composition: f64, source_time: f64| {
        let shrink = webcam::zoom_shrink_at(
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

    let batch_len = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(BATCH_BYTES / frame_len.max(1))
        .clamp(1, 16);
    let (decoded_tx, decoded_rx) = sync_channel::<Batch>(1);
    let (composited_tx, composited_rx) = sync_channel::<Batch>(1);
    let (spent_tx, spent_rx) = channel::<Batch>();
    for _ in 0..BATCHES_IN_FLIGHT {
        let _ = spent_tx.send(Batch::default());
    }

    // This thread decodes, one composites on every core and one feeds the
    // encoder, so none of the three waits for the others' pipes.
    let render_result = std::thread::scope(|scope| -> Result<()> {
        scope.spawn(move || {
            let cutouts = Mutex::new(Vec::new());
            for mut batch in decoded_rx {
                batch.jobs[..batch.len]
                    .par_iter_mut()
                    .for_each(|job| composite(job, size, webcam_export, &cutouts));
                if composited_tx.send(batch).is_err() {
                    break;
                }
            }
        });
        let writer = scope.spawn(move || -> Result<()> {
            for batch in composited_rx {
                for job in &batch.jobs[..batch.len] {
                    stdin.write_all(&job.screen).map_err(|error| {
                        anyhow!("the camera-layer export encoder closed: {error}")
                    })?;
                }
                let _ = spent_tx.send(batch);
            }
            Ok(())
        });

        let mut feed = CameraFeed::default();
        let mut index = 0;
        let read = loop {
            // Nothing comes back once the encoder has stopped taking frames.
            let Ok(mut batch) = spent_rx.recv() else {
                break Ok(());
            };
            batch.len = 0;
            while batch.len < batch_len && index < total_frames {
                if cancellation_requested(cancellation) {
                    break;
                }
                if batch.jobs.len() == batch.len {
                    batch.jobs.push(Job::default());
                }
                let job = &mut batch.jobs[batch.len];
                job.screen.resize(frame_len, 0);
                if decoder.stdout.read_exact(&mut job.screen).is_err() {
                    index = total_frames;
                    break;
                }
                job.layouts.clear();
                let composition = index as f64 / fps;
                let source_time = mapping
                    .source_at(composition)
                    .unwrap_or(state.trim_start_seconds + composition);
                let frame = layout_at(composition, source_time);
                if frame.camera_alpha > 0.0 {
                    let target = webcam_export
                        .track_at(source_time)
                        .clamp(0.0, webcam_export.last_frame.max(0.0));
                    feed.advance(webcam_export, target, fps, camera_size);
                    if !feed.frame.is_empty() {
                        job.camera.clone_from(&feed.frame);
                        job.camera_size = feed.size;
                        let strength = webcam::camera_blur_strength(
                            state.zoom_camera.motion_blur,
                            fps,
                            frame.camera_alpha,
                        );
                        let span = strength / fps;
                        let count = if strength > 0.0 {
                            let before = layout_at((composition - span).max(0.0), source_time);
                            webcam::trail_sample_count(frame, before, size)
                        } else {
                            1
                        };
                        job.layouts.extend((1..count).map(|sample| {
                            let back = span * (count - sample) as f64 / (count - 1) as f64;
                            layout_at((composition - back).max(0.0), source_time)
                        }));
                        job.layouts.push(frame);
                    }
                }
                batch.len += 1;
                index += 1;
            }
            if cancellation_requested(cancellation) {
                break Err(anyhow!("export cancelled"));
            }
            if batch.len == 0 || decoded_tx.send(batch).is_err() {
                break Ok(());
            }
        };
        drop(decoded_tx);
        let written = writer
            .join()
            .map_err(|_| anyhow!("the camera-layer export writer stopped"))?;
        read.and(written)
    });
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

    fn pixel_at(path: &Path, seconds: f64, x: usize, y: usize) -> [u8; 3] {
        let output = super::super::ffmpeg::ffmpeg_command()
            .args(["-hide_banner", "-loglevel", "error", "-ss"])
            .arg(format!("{seconds}"))
            .arg("-i")
            .arg(path)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .expect("ffmpeg decodes the frame");
        assert!(output.status.success());
        let offset = (y * 320 + x) * 3;
        [
            output.stdout[offset],
            output.stdout[offset + 1],
            output.stdout[offset + 2],
        ]
    }

    #[test]
    fn an_imported_clip_plays_at_its_own_speed_and_holds_its_last_frame() {
        if super::super::ffmpeg::ffmpeg_command()
            .arg("-version")
            .output()
            .is_err()
            || super::super::hardware_encode::software_h264_encoder().is_none()
        {
            assert!(std::env::var_os("APEXSHOT_REQUIRE_MEDIA_TESTS").is_none());
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "apexshot-webcam-speed-{}-{}",
            std::process::id(),
            EXPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Green, then blue after half a second, then white: longer than the
        // recording it is laid over.
        let long = dir.join("long.mp4");
        let status = super::super::ffmpeg::ffmpeg_command()
            .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("color=c=green:s=320x180:r=30:d=0.5[a];color=c=blue:s=320x180:r=30:d=0.5[b];color=c=white:s=320x180:r=30:d=2[c];[a][b][c]concat=n=3")
            .args(["-pix_fmt", "yuv420p", "-c:v", "libx264"])
            .arg(&long)
            .status()
            .expect("ffmpeg starts");
        assert!(status.success());
        let short = dir.join("short.mp4");
        make_video(&short, "green", 0.3);

        for (camera, late) in [(long, [0, 0, 255]), (short, [0, 128, 0])] {
            let screen = dir.join("screen.mp4");
            let _ = std::fs::remove_file(&screen);
            make_video(&screen, "red", 1.0);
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
            state.webcam_layouts = Some(webcam::LayoutSettings {
                default_layout: webcam::CameraLayout::FullscreenCamera,
                ..webcam::LayoutSettings::default()
            });
            assert!(apply(&state, &screen, None).expect("webcam export pass succeeds"));
            let near = |seconds, want: [u8; 3]| {
                let got = pixel_at(&screen, seconds, 160, 90);
                assert!(
                    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40),
                    "at {seconds}s: {got:?}, wanted {want:?}"
                );
            };
            near(0.2, [0, 128, 0]);
            near(0.8, late);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
