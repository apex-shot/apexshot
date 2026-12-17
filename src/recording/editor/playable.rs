//! Finish an editable recording without baking the cursor into the editor's source.
use super::cursor_sprite;
use super::ffmpeg;
use super::model::CursorSettings;
use super::recording_id::{
    recording_directory, recording_id_of, RECORDING_ID_PREFIX, RECORDING_SIDECAR_NAME,
};
use super::sidecar::{CursorMotion, PointerSidecar};
use anyhow::{ensure, Context as _};
use gtk4::cairo::{Context, Format, ImageSurface, Operator};
use std::fs;
use std::io::Write;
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
        render(video, &mut track, &staged, &id, &ext)?;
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

fn render(
    video: &Path,
    track: &mut PointerSidecar,
    output: &Path,
    id: &str,
    ext: &str,
) -> anyhow::Result<()> {
    // Follow the actual capture, not the current settings: a hardware fallback
    // may have produced 4:2:0, and the user can change tiers while saving.
    #[cfg(target_os = "linux")]
    let (meta, full_chroma) = {
        let (meta, format) = ffmpeg::probe_metadata_with_format(video)?;
        let full_chroma = ext == "mp4"
            && format.as_deref() == Some("yuv444p")
            && super::hardware_encode::software_h264_encoder() == Some("libx264");
        (meta, full_chroma)
    };
    #[cfg(not(target_os = "linux"))]
    let (meta, full_chroma) = (ffmpeg::probe_metadata(video)?, false);
    let (w, h) = (meta.width, meta.height);
    #[cfg(target_os = "linux")]
    track.recover_fullscreen_region(video, w, h);
    let fps = meta.export_frame_rate();
    let mut surface = ImageSurface::create(Format::ARgb32, w as i32, h as i32)?;
    // Use the same coordinate transform as the pointer hotspot, not the
    // editor's presentation scale. Cropping alone must not resize the mouse.
    let (_, height) = track.map_to_video(0.0, desktop_cursor_size(), w.into(), h.into());
    let unit = height / 48.0;
    let motion = CursorMotion {
        rotation_ratio: 0.0,
        ..Default::default()
    };
    let mut command = ffmpeg::ffmpeg_command();
    command
        .args(["-nostdin", "-n", "-v", "error", "-xerror", "-i"])
        .arg(video)
        .args([
            "-f",
            "rawvideo",
            "-pixel_format",
            "bgra",
            "-video_size",
            &format!("{w}x{h}"),
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-filter_complex",
            if full_chroma {
                "[0:v:0][1:v]overlay=alpha=premultiplied:format=yuv444[v]"
            } else {
                "[0:v:0][1:v]overlay=alpha=premultiplied[v]"
            },
            "-map",
            "[v]",
            "-map",
            "0:a?",
            "-c:a",
            "copy",
        ]);
    match ext {
        "webm" => {
            #[cfg(target_os = "linux")]
            let encoder = if crate::recording::backend::ffmpeg_encoder_available("libvpx-vp9") {
                "libvpx-vp9"
            } else {
                "libvpx"
            };
            #[cfg(not(target_os = "linux"))]
            let encoder = "libvpx-vp9";
            command.args([
                "-c:v",
                encoder,
                "-deadline",
                "realtime",
                "-cpu-used",
                "5",
                "-b:v",
                "8M",
            ]);
        }
        "ogv" => {
            command.args(["-c:v", "libtheora", "-q:v", "9"]);
        }
        _ => {
            #[cfg(target_os = "linux")]
            if full_chroma {
                // x264 CRF 0 preserves every decoded sample outside the cursor.
                command.args([
                    "-c:v", "libx264", "-preset", "veryfast", "-crf", "0", "-pix_fmt", "yuv444p",
                ]);
            } else {
                command.args(ffmpeg::software_h264_args(
                    super::hardware_encode::software_h264_encoder().context("no H.264 encoder")?,
                    16,
                ));
            }
            #[cfg(not(target_os = "linux"))]
            command.args([
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p",
            ]);
            command.args([
                "-metadata",
                &format!("description={RECORDING_ID_PREFIX}{id}"),
                "-movflags",
                "+faststart",
            ]);
        }
    }
    let mut child = command.arg(output).stdin(Stdio::piped()).spawn()?;
    // Stream a transparent layer rather than writing uncompressed frames to disk.
    let mut input = child.stdin.take().unwrap();
    let written = (|| -> anyhow::Result<()> {
        for index in 0..(meta.duration_seconds * fps).ceil() as usize {
            let time = index as f64 / fps;
            let cr = Context::new(&surface)?;
            cr.set_operator(Operator::Clear);
            cr.paint()?;
            cr.set_operator(Operator::Over);
            if let Some(frame) = track.presented_in_video_at(time, motion, w.into(), h.into()) {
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
            drop(cr);
            let pixels = surface.data().map_err(|err| anyhow::anyhow!("{err}"))?;
            if let Err(err) = input.write_all(&pixels) {
                // The audio track may outlast the screen. In that case ffmpeg
                // closes the overlay input at video EOF; check its exit and
                // the finished duration below before accepting the result.
                if err.kind() == std::io::ErrorKind::BrokenPipe {
                    break;
                }
                return Err(err.into());
            }
        }
        Ok(())
    })();
    drop(input);
    let status = child.wait()?;
    ensure!(status.success(), "cursor encoder exited with {status}");
    written?;
    let rendered = ffmpeg::probe_metadata(output)?;
    ensure!(
        rendered.width == w
            && rendered.height == h
            && rendered.duration_seconds + 1.0 / fps >= meta.duration_seconds,
        "incomplete playable recording"
    );
    Ok(())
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
    render(&video, &mut track, &output, &id, "mp4").unwrap();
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
