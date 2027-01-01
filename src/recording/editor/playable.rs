//! Finish an editable recording without baking the cursor into the editor's source.
use super::cursor_blend::{self, Chroma, FrameLayout, Patch};
use super::cursor_sprite;
use super::ffmpeg;
use super::model::CursorSettings;
use super::recording_id::{
    recording_directory, recording_id_of, RECORDING_ID_PREFIX, RECORDING_SIDECAR_NAME,
};
use super::sidecar::{CursorFrame, CursorMotion, PointerSidecar};
use anyhow::{ensure, Context as _};
use gtk4::cairo::{Context, Format, ImageSurface, Operator};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;

#[cfg(target_os = "linux")]
pub(crate) async fn finish(path: &Path) {
    let video = path.to_owned();
    match tokio::task::spawn_blocking(move || publish(&video)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => eprintln!("[recording] kept original recording: {err:#}"),
        Err(err) => eprintln!("[recording] cursor rendering failed: {err}"),
    }
}

pub fn publish(video: &Path) -> anyhow::Result<()> {
    let ext = video
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "mp4" | "webm" | "ogv") {
        return Ok(());
    }
    let original = PointerSidecar::resolved_sidecar_path(video);
    if !original.is_file() {
        return Ok(());
    }
    let mut track = PointerSidecar::load(&original)?;
    if !track.can_render_cursor_overlay() {
        return Ok(());
    }

    let id = recording_id_of(video).unwrap_or_else(|| gtk4::glib::uuid_string_random().to_string());
    let folder = recording_directory(&id);
    let sidecar = if ext == "mp4" {
        folder.join(RECORDING_SIDECAR_NAME)
    } else {
        original.clone()
    };
    let source = sidecar.with_extension("source");
    if source.exists() {
        return Ok(());
    }
    let stamp = fs::metadata(video)?;
    let staged = video.with_file_name(format!(
        ".apexshot-{}.{ext}",
        gtk4::glib::uuid_string_random()
    ));
    let migrate = original != sidecar;
    let manifest = |path: &Path| {
        let mut name = path.as_os_str().to_owned();
        name.push(".recording.json");
        std::path::PathBuf::from(name)
    };
    // Only remove directories we created. Windows already owns an ID folder
    // with cursor images, camera and manifest; Linux starts with a path hash.
    if migrate {
        fs::create_dir_all(folder.parent().unwrap())?;
        fs::create_dir(&folder)?;
    }
    let mut created_source = false;
    let result = (|| -> anyhow::Result<()> {
        if migrate {
            fs::copy(&original, &sidecar)?;
            if manifest(&original).is_file() {
                fs::copy(manifest(&original), manifest(&sidecar))?;
            }
        }
        render(video, &mut track, &staged, &id, &ext, true)?;
        if ext == "mp4" {
            ensure!(
                recording_id_of(&staged).as_deref() == Some(id.as_str()),
                "missing recording ID"
            );
        }
        fs::set_permissions(&staged, stamp.permissions())?;
        fs::create_dir(&source)?;
        created_source = true;
        if track.screen_file.is_some() {
            // A composited webcam already has a separate clean source.
            ensure!(
                track.editable_video_path(video).is_some(),
                "missing webcam source"
            );
        } else {
            let clean = source
                .join("screen")
                .with_extension(video.extension().unwrap());
            if fs::hard_link(video, &clean).is_err() {
                fs::copy(video, &clean)?;
            }
        }
        let current = fs::metadata(video)?;
        ensure!(
            current.len() == stamp.len() && current.modified()? == stamp.modified()?,
            "recording changed during cursor rendering"
        );
        fs::rename(&staged, video).context("could not publish playable recording")
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
        if migrate {
            let _ = fs::remove_dir_all(folder);
        } else if created_source {
            let _ = fs::remove_dir_all(source);
        }
    } else if migrate {
        let _ = fs::remove_file(manifest(&original));
        let _ = fs::remove_file(original);
    }
    result
}

#[cfg(target_os = "linux")]
fn desktop_cursor_size() -> f64 {
    use gtk4::gio::{self, prelude::SettingsExt};
    if let Some(size) = std::env::var("XCURSOR_SIZE")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|size| *size > 0)
    {
        return f64::from(size);
    }
    let schema = "org.gnome.desktop.interface";
    if crate::gnome_extension::is_gnome_session()
        && gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(schema, true))
            .is_some_and(|schema| schema.has_key("cursor-size"))
    {
        return f64::from(gio::Settings::new(schema).int("cursor-size").max(1));
    }
    24.0
}

#[cfg(windows)]
fn desktop_cursor_size() -> f64 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYCURSOR};
    // SAFETY: reads a scalar system metric and takes no pointers.
    let height = unsafe { GetSystemMetrics(SM_CYCURSOR) };
    if height > 0 {
        f64::from(height)
    } else {
        32.0
    }
}

/// Side of the square the pointer is drawn into. The art is 48 units with its
/// hotspot inside it, so 128 units leave room for the shadow on every side.
fn patch_side(unit: f64) -> i32 {
    (unit * 128.0).ceil() as i32 + 2
}

/// Draw the pointer of `frame` into `patch` and return where the patch's
/// top-left corner belongs in the video.
fn draw_patch(patch: &ImageSurface, frame: &CursorFrame, unit: f64) -> anyhow::Result<(i64, i64)> {
    let half = f64::from(patch.width() / 2);
    // A whole-pixel corner keeps the pointer's sub-pixel position in the art.
    let (x, y) = ((frame.x - half).floor(), (frame.y - half).floor());
    let cr = Context::new(patch)?;
    cr.set_operator(Operator::Clear);
    cr.paint()?;
    cr.set_operator(Operator::Over);
    cr.translate(-x, -y);
    cr.scale(unit, unit);
    cursor_sprite::draw_recorded(
        &cr,
        frame.x / unit,
        frame.y / unit,
        1.0,
        1.0,
        frame,
        None,
        CursorSettings::default(),
        frame.alpha,
    );
    Ok((x as i64, y as i64))
}

/// Raw frames are megabytes each, and the default 64 KiB pipe buffer costs a
/// context switch every few rows. A refusal leaves the default in place.
#[cfg(target_os = "linux")]
fn widen_pipe(pipe: &impl std::os::fd::AsRawFd) {
    // SAFETY: the descriptor is open and owned by the caller for the whole call.
    unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 1 << 20) };
}

/// One way to encode the finished video.
struct Encoder {
    chroma: Chroma,
    args: Vec<String>,
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The GPU encoder, when this session records with NVENC and it can hold the
/// source's chroma.
#[cfg(target_os = "linux")]
fn hardware_encoder(source_full_chroma: bool, fps: f64) -> Option<Encoder> {
    if !crate::recording::wf_recorder::should_use_nvenc() {
        return None;
    }
    let chroma = if source_full_chroma && super::hardware_encode::recording_nvenc_444_works() {
        Chroma::Full
    } else {
        Chroma::Half
    };
    // Close to the source: these quantizers measure above the CPU path.
    let (qp, profile) = match chroma {
        Chroma::Full => ("10", "high444p"),
        Chroma::Half => ("16", "high"),
    };
    let gop = ((fps * 2.0).round() as u32).max(1).to_string();
    Some(Encoder {
        chroma,
        args: strings(&[
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p5",
            "-tune",
            "hq",
            "-rc",
            "constqp",
            "-qp",
            qp,
            "-profile:v",
            profile,
            "-pix_fmt",
            chroma.pix_fmt(),
            "-g",
            &gop,
        ]),
    })
}

/// The CPU encoder for `ext`, which every machine has.
fn software_encoder(ext: &str, source_full_chroma: bool) -> anyhow::Result<Encoder> {
    let (chroma, args) = match ext {
        "webm" => {
            #[cfg(target_os = "linux")]
            let encoder = if crate::recording::backend::ffmpeg_encoder_available("libvpx-vp9") {
                "libvpx-vp9"
            } else {
                "libvpx"
            };
            #[cfg(not(target_os = "linux"))]
            let encoder = "libvpx-vp9";
            let args = [
                "-c:v",
                encoder,
                "-deadline",
                "realtime",
                "-cpu-used",
                "5",
                "-b:v",
                "8M",
            ];
            (Chroma::Half, strings(&args))
        }
        "ogv" => (Chroma::Half, strings(&["-c:v", "libtheora", "-q:v", "9"])),
        _ => {
            #[cfg(target_os = "linux")]
            let h264 = {
                let name =
                    super::hardware_encode::software_h264_encoder().context("no H.264 encoder")?;
                if source_full_chroma && name == "libx264" {
                    // CRF 0 preserves every decoded sample outside the cursor,
                    // whatever the preset; a fast one spares the CPU.
                    let args = [
                        "-c:v",
                        "libx264",
                        "-preset",
                        "superfast",
                        "-crf",
                        "0",
                        "-pix_fmt",
                        "yuv444p",
                    ];
                    (Chroma::Full, strings(&args))
                } else {
                    (Chroma::Half, ffmpeg::software_h264_args(name, 16))
                }
            };
            #[cfg(not(target_os = "linux"))]
            let h264 = {
                let _ = source_full_chroma;
                let args = [
                    "-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p",
                ];
                (Chroma::Half, strings(&args))
            };
            h264
        }
    };
    Ok(Encoder { chroma, args })
}

/// What raw frames lose between the decoder and the encoder.
struct Source {
    /// Input options that restate the source's colour tags.
    colour: Vec<String>,
    /// The stream's base rate. Unlike the average it cannot drop frames from
    /// footage with uneven timing.
    rate: Option<f64>,
}

fn probe_source(video: &Path) -> anyhow::Result<Source> {
    let output = ffmpeg::ffprobe_command()
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=r_frame_rate,color_range,color_space,color_primaries,color_transfer",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(video)
        .output()?;
    ensure!(output.status.success(), "could not read the video stream");
    let mut source = Source {
        colour: Vec::new(),
        rate: None,
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        if key == "r_frame_rate" {
            source.rate = base_rate(value);
        } else if let Some(option) = colour_option(key, value) {
            source.colour.extend([option.to_owned(), value.to_owned()]);
        }
    }
    Ok(source)
}

/// The input option that restates one probed colour tag. Only values that
/// describe YUV frames qualify: an RGB tag such as `gbr` is rejected for raw
/// YUV input and would fail the whole encode.
fn colour_option(key: &str, value: &str) -> Option<&'static str> {
    let (option, known): (_, &[&str]) = match key {
        "color_range" => ("-color_range", &["tv", "pc"]),
        "color_space" => (
            "-colorspace",
            &["bt709", "smpte170m", "bt470bg", "bt2020nc"],
        ),
        "color_primaries" => (
            "-color_primaries",
            &["bt709", "smpte170m", "bt470bg", "bt2020"],
        ),
        "color_transfer" => (
            "-color_trc",
            &["bt709", "smpte170m", "iec61966-2-1", "bt2020-10"],
        ),
        _ => return None,
    };
    known.contains(&value).then_some(option)
}

/// A usable `r_frame_rate`. Millisecond time bases report rates such as
/// 1000/1, which are not frame rates.
fn base_rate(value: &str) -> Option<f64> {
    let (numerator, denominator) = value.split_once('/')?;
    let rate = numerator.parse::<f64>().ok()? / denominator.parse::<f64>().ok()?;
    (1.0..=240.0).contains(&rate).then_some(rate)
}

fn render(
    video: &Path,
    track: &mut PointerSidecar,
    output: &Path,
    id: &str,
    ext: &str,
    allow_hardware: bool,
) -> anyhow::Result<()> {
    // Follow the actual capture, not the current settings: a hardware fallback
    // may have produced 4:2:0, and the user can change tiers while saving.
    #[cfg(target_os = "linux")]
    let (meta, full_chroma) = {
        let (meta, format) = ffmpeg::probe_metadata_with_format(video)?;
        let full_chroma = ext == "mp4" && format.as_deref() == Some("yuv444p");
        (meta, full_chroma)
    };
    #[cfg(not(target_os = "linux"))]
    let (meta, full_chroma) = (ffmpeg::probe_metadata(video)?, false);
    let (w, h) = (meta.width, meta.height);
    #[cfg(target_os = "linux")]
    track.recover_fullscreen_region(video, w, h);

    let source = probe_source(video)?;
    let job = Burn {
        video,
        output,
        id,
        ext,
        width: w,
        height: h,
        fps: source.rate.unwrap_or_else(|| meta.export_frame_rate()),
        colour: source.colour,
    };
    #[cfg(target_os = "linux")]
    if let Some(encoder) = (allow_hardware && ext == "mp4")
        .then(|| hardware_encoder(full_chroma, job.fps))
        .flatten()
    {
        match job.run(track, &encoder) {
            Ok(()) => return job.verify(meta.duration_seconds),
            Err(err) => {
                eprintln!("[recording] GPU cursor encode failed, using the CPU: {err:#}");
                let _ = fs::remove_file(output);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = allow_hardware;
    job.run(track, &software_encoder(ext, full_chroma)?)?;
    job.verify(meta.duration_seconds)
}

/// A finished video to produce from `video` and its pointer track.
struct Burn<'a> {
    video: &'a Path,
    output: &'a Path,
    id: &'a str,
    ext: &'a str,
    width: u32,
    height: u32,
    fps: f64,
    colour: Vec<String>,
}

impl Burn<'_> {
    /// Decode to raw frames, blend the pointer into each, and encode them.
    /// Only the pixels under the pointer are touched, so neither side converts
    /// or composites a whole frame.
    fn run(&self, track: &PointerSidecar, encoder: &Encoder) -> anyhow::Result<()> {
        let layout = FrameLayout {
            width: self.width as usize,
            height: self.height as usize,
            chroma: encoder.chroma,
        };
        let pix_fmt = encoder.chroma.pix_fmt();
        let fps = self.fps.to_string();

        let mut encode = ffmpeg::ffmpeg_command();
        encode
            .args(["-nostdin", "-n", "-v", "error", "-xerror"])
            .args(["-f", "rawvideo", "-pixel_format", pix_fmt, "-video_size"])
            .arg(format!("{}x{}", self.width, self.height))
            .args(["-framerate", &fps])
            .args(&self.colour)
            .args(["-i", "pipe:0", "-i"])
            .arg(self.video)
            .args(["-map", "0:v:0", "-map", "1:a?", "-map_metadata", "1"])
            .args(["-c:a", "copy"])
            .args(&encoder.args);
        if self.ext == "mp4" {
            encode.args([
                "-metadata",
                &format!("description={RECORDING_ID_PREFIX}{}", self.id),
                "-movflags",
                "+faststart",
            ]);
        }

        let mut decoding = ffmpeg::ffmpeg_command()
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(self.video)
            // Constant frame rate from time zero, so frame N is at N / fps.
            .args(["-map", "0:v:0", "-vf"])
            .arg(format!("fps=fps={fps}:start_time=0"))
            .args(["-pix_fmt", pix_fmt, "-f", "rawvideo", "pipe:1"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut encoding = match encode.arg(self.output).stdin(Stdio::piped()).spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = decoding.kill();
                let _ = decoding.wait();
                return Err(err.into());
            }
        };
        let mut decoded = decoding.stdout.take().unwrap();
        let mut input = encoding.stdin.take().unwrap();
        #[cfg(target_os = "linux")]
        {
            widen_pipe(&decoded);
            widen_pipe(&input);
        }
        let copied = self.copy_frames(track, layout, &mut decoded, &mut input);
        drop(input);
        drop(decoded);
        // A side that stopped early leaves the other blocked or unfinished.
        if copied.is_err() {
            let _ = decoding.kill();
        }
        let encoded = encoding.wait()?;
        let decode = decoding.wait()?;
        ensure!(encoded.success(), "cursor encoder exited with {encoded}");
        copied?;
        ensure!(decode.success(), "cursor decoder exited with {decode}");
        Ok(())
    }

    fn copy_frames(
        &self,
        track: &PointerSidecar,
        layout: FrameLayout,
        decoded: &mut impl Read,
        sink: &mut impl Write,
    ) -> anyhow::Result<()> {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        // Use the same coordinate transform as the pointer hotspot, not the
        // editor's presentation scale. Cropping alone must not resize the mouse.
        let (_, cursor_height) = track.map_to_video(0.0, desktop_cursor_size(), width, height);
        let unit = cursor_height / 48.0;
        let motion = CursorMotion {
            rotation_ratio: 0.0,
            ..Default::default()
        };
        let side = patch_side(unit);
        let mut patch = ImageSurface::create(Format::ARgb32, side, side)?;
        let stride = patch.stride() as usize;
        let mut frame = Vec::with_capacity(layout.len());
        for index in 0u64.. {
            frame.clear();
            decoded
                .by_ref()
                .take(layout.len() as u64)
                .read_to_end(&mut frame)?;
            if frame.is_empty() {
                break;
            }
            ensure!(frame.len() == layout.len(), "incomplete decoded frame");
            let time = index as f64 / self.fps;
            if let Some(cursor) = track.presented_in_video_at(time, motion, width, height) {
                let (x, y) = draw_patch(&patch, &cursor, unit)?;
                let pixels = patch.data().map_err(|err| anyhow::anyhow!("{err}"))?;
                let patch = Patch {
                    pixels: &pixels,
                    stride,
                    side: side as usize,
                    x,
                    y,
                };
                cursor_blend::blend(&mut frame, layout, &patch);
            }
            sink.write_all(&frame)?;
        }
        Ok(())
    }

    fn verify(&self, duration_seconds: f64) -> anyhow::Result<()> {
        let rendered = ffmpeg::probe_metadata(self.output)?;
        ensure!(
            rendered.width == self.width
                && rendered.height == self.height
                && rendered.duration_seconds + 1.0 / self.fps >= duration_seconds,
            "incomplete playable recording"
        );
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn full_chroma_cursor_pass_only_changes_the_cursor_region() {
    use super::sidecar::{CaptureRegion, CursorKind, PointerSample};

    if super::hardware_encode::software_h264_encoder() != Some("libx264") {
        return;
    }
    let id = gtk4::glib::uuid_string_random();
    let dir = std::env::temp_dir().join(format!("apexshot-cursor-{id}"));
    fs::create_dir(&dir).unwrap();
    let video = dir.join("source.mp4");
    let output = dir.join("playable.mp4");
    assert!(ffmpeg::ffmpeg_command()
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=640x360:r=30:d=0.2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv444p"
        ])
        .arg(&video)
        .status()
        .unwrap()
        .success());
    let mut track = PointerSidecar::new(
        0,
        CaptureRegion {
            x: 0,
            y: 0,
            w: 640,
            h: 360,
        },
    );
    track.pointer.push(PointerSample {
        t: 0.0,
        x: 32.0,
        y: 32.0,
        kind: CursorKind::Default,
        cursor_id: None,
    });
    render(&video, &mut track, &output, &id, "mp4", false).unwrap();
    let (_, format) = ffmpeg::probe_metadata_with_format(&output).unwrap();
    assert_eq!(format.as_deref(), Some("yuv444p"));
    let decode = |path: &Path| {
        let result = ffmpeg::ffmpeg_command()
            .args(["-v", "error", "-i"])
            .arg(path)
            .args([
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "yuv444p",
                "-",
            ])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout.len(), 640 * 360 * 3);
        result.stdout
    };
    let before = decode(&video);
    let after = decode(&output);
    fs::remove_dir_all(dir).unwrap();
    assert!(before != after, "the pointer must be visible");
    for (a, b) in before.chunks_exact(640).zip(after.chunks_exact(640)) {
        assert_eq!(&a[320..], &b[320..], "the other half must be lossless");
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn the_pointer_patch_matches_a_full_frame_drawing() {
    use super::sidecar::CursorKind::*;
    const SIZE: i32 = 400;
    let pixels = |surface: &mut ImageSurface| surface.data().unwrap().to_vec();
    for unit in [0.625, 1.0, 2.5] {
        for kind in [
            Default, Hand, Text, Crosshair, Move, Wait, ResizeH, ResizeV, ResizeDiag,
        ] {
            let frame = CursorFrame {
                x: 200.3,
                y: 180.7,
                kind,
                alpha: 1.0,
                rotation: 0.0,
                cursor_id: None,
            };
            let mut full = ImageSurface::create(Format::ARgb32, SIZE, SIZE).unwrap();
            {
                let cr = Context::new(&full).unwrap();
                cr.scale(unit, unit);
                cursor_sprite::draw_recorded(
                    &cr,
                    frame.x / unit,
                    frame.y / unit,
                    1.0,
                    1.0,
                    &frame,
                    None,
                    CursorSettings::default(),
                    frame.alpha,
                );
            }
            let side = patch_side(unit);
            let mut patch = ImageSurface::create(Format::ARgb32, side, side).unwrap();
            let (left, top) = draw_patch(&patch, &frame, unit).unwrap();
            let (full, patch) = (pixels(&mut full), pixels(&mut patch));
            assert!(full.iter().any(|byte| *byte != 0), "{kind:?} drew nothing");
            for (index, pixel) in full.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (
                    index as i64 % i64::from(SIZE) - left,
                    index as i64 / i64::from(SIZE) - top,
                );
                let expected =
                    if (0..i64::from(side)).contains(&x) && (0..i64::from(side)).contains(&y) {
                        let at = (y * i64::from(side) + x) as usize * 4;
                        &patch[at..at + 4]
                    } else {
                        &[0; 4][..]
                    };
                // Cairo's fixed-point sampling may differ by a rounding step
                // once the drawing is translated.
                assert!(
                    pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 2),
                    "{kind:?} at unit {unit}, pixel {index}: {pixel:?} != {expected:?}"
                );
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn saving_the_pointer_keeps_audio_colour_tags_and_the_recording_id() {
    use super::sidecar::{CaptureRegion, CursorKind, PointerSample};

    let Some(h264) = super::hardware_encode::software_h264_encoder() else {
        return;
    };
    let id = gtk4::glib::uuid_string_random();
    let dir = std::env::temp_dir().join(format!("apexshot-cursor-{id}"));
    fs::create_dir(&dir).unwrap();
    let video = dir.join("source.mp4");
    let output = dir.join("playable.mp4");
    assert!(ffmpeg::ffmpeg_command()
        .args(["-v", "error"])
        .args(["-f", "lavfi", "-i", "testsrc=s=320x240:r=30:d=0.5"])
        .args(["-f", "lavfi", "-i", "sine=duration=0.5"])
        .args([
            "-vf",
            "setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=iec61966-2-1",
        ])
        .args(["-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&video)
        .status()
        .unwrap()
        .success());
    let mut track = PointerSidecar::new(
        0,
        CaptureRegion {
            x: 0,
            y: 0,
            w: 320,
            h: 240,
        },
    );
    track.pointer.push(PointerSample {
        t: 0.0,
        x: 32.0,
        y: 32.0,
        kind: CursorKind::Default,
        cursor_id: None,
    });

    render(&video, &mut track, &output, &id, "mp4", false).unwrap();

    let meta = ffmpeg::probe_metadata(&output).unwrap();
    assert!(meta.has_audio);
    assert_eq!((meta.width, meta.height), (320, 240));
    assert_eq!(recording_id_of(&output).as_deref(), Some(id.as_str()));
    let colour = probe_source(&output).unwrap().colour;
    assert_eq!(colour, probe_source(&video).unwrap().colour);
    assert!(colour.contains(&"iec61966-2-1".to_string()));

    // A source that cannot be read fails without publishing anything.
    let broken = dir.join("broken.mp4");
    let missing = dir.join("never.mp4");
    fs::write(&broken, b"not a video").unwrap();
    assert!(render(&broken, &mut track, &missing, &id, "mp4", false).is_err());
    assert!(!missing.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn only_a_real_frame_rate_overrides_the_average() {
    assert_eq!(base_rate("60/1"), Some(60.0));
    assert_eq!(base_rate("30000/1001"), Some(30_000.0 / 1001.0));
    for value in ["1000/1", "0/0", "1/0", "60", "n/a"] {
        assert_eq!(base_rate(value), None, "{value}");
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn only_yuv_colour_tags_are_restated() {
    assert_eq!(colour_option("color_space", "bt709"), Some("-colorspace"));
    assert_eq!(
        colour_option("color_transfer", "iec61966-2-1"),
        Some("-color_trc")
    );
    for (key, value) in [
        ("color_space", "gbr"),
        ("color_space", "unknown"),
        ("color_range", "reserved"),
        ("width", "1920"),
    ] {
        assert_eq!(colour_option(key, value), None, "{key}={value}");
    }
}
