//! The export sheet and the progress card, over the full editor's settings.
use super::{theme::Theme, view::choices, widgets as w, Clip, Editor, VideoEditState};
use crate::recording::editor::{
    export_rate,
    export_settings::{Codec, ExportPhase, ExportProgress, ExportSettings, HardwarePreference},
    ffmpeg, hardware_encode,
    model::format_size,
    window::{
        export_options::{
            estimate_bytes, nearest_quality_index, selected_crf, CodecAvailability, QUALITY_CHOICES,
        },
        footer::reserve_copy_export_path,
    },
};
use rune::{col, el, row, Color, El, FileDialogOptions, Tx, Waker};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Instant,
};

/// What the sheet holds until an export starts.
#[derive(Clone, Copy)]
pub(super) struct Output {
    resolution: Option<u32>,
    fps: Option<u32>,
    codec: Codec,
    quality: usize,
    /// The project's own tier; leaving it selected keeps its CRF.
    initial_quality: usize,
    hardware: bool,
}

impl Output {
    pub fn new(m: &VideoEditState) -> Self {
        let quality = nearest_quality_index(m.quality.crf());
        Self {
            resolution: None,
            fps: None,
            codec: Codec::H264,
            quality,
            initial_quality: quality,
            hardware: false,
        }
    }

    fn settings(&self) -> ExportSettings {
        ExportSettings {
            resolution: self.resolution,
            fps: self.fps,
            codec: self.codec,
            crf: selected_crf(self.initial_quality, self.quality),
            hardware: if self.hardware {
                HardwarePreference::Auto
            } else {
                HardwarePreference::Software
            },
        }
        .sanitized()
    }
}

pub(super) fn probe_codecs(wake: Waker) -> mpsc::Receiver<CodecAvailability> {
    super::background(wake, || {
        let ok = |codec, hardware| hardware_encode::codec_export_available(codec, hardware);
        CodecAvailability {
            h264_software: ok(Codec::H264, HardwarePreference::Software),
            h264_auto: ok(Codec::H264, HardwarePreference::Auto),
            hevc_software: ok(Codec::Hevc, HardwarePreference::Software),
            hevc_auto: ok(Codec::Hevc, HardwarePreference::Auto),
        }
    })
}

/// A running export. Dropping it cancels and reaps the encoder.
pub(super) struct Job {
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<anyhow::Result<PathBuf>>>,
    progress: Arc<ExportProgress>,
    started: Instant,
    copy: bool,
    was_trial: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.cancel.store(true, Ordering::Release);
            let _ = worker.join();
        }
    }
}

impl Job {
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_some_and(|job| job.is_finished())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Percent, phase and remaining time: everything the card repaints for.
    pub fn snapshot(&self) -> (u32, ExportPhase, u64) {
        let fraction = self.progress.fraction();
        let elapsed = self.started.elapsed().as_secs_f64();
        let left = if fraction > 0.03 && elapsed > 1.0 {
            (elapsed * (1.0 - fraction) / fraction).ceil() as u64
        } else {
            0
        };
        ((fraction * 100.0) as u32, self.progress.phase(), left)
    }

    pub fn finish(mut self) -> Finished {
        let cancelled = self.cancel.load(Ordering::Acquire);
        let result = match self.worker.take().map(thread::JoinHandle::join) {
            Some(Ok(result)) => result,
            _ => Err(anyhow::anyhow!("Export worker stopped")),
        };
        match result {
            Ok(path) => {
                let mut config = crate::config::load_config();
                if !self.copy && config.remember_video_export_dir(&path) {
                    let _ = crate::config::save_config(&config);
                }
                let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                let mut notes = vec![format!(
                    "{}  ·  {}",
                    format_size(size),
                    export_rate::format_duration(self.started.elapsed().as_secs_f64())
                )];
                if self.copy {
                    notes.push(
                        match crate::utils::clipboard::copy_uri_to_clipboard(&path) {
                            Ok(()) => "File copied to clipboard".into(),
                            Err(e) => format!("Exported, but could not copy: {e}"),
                        },
                    );
                }
                if let Some(note) = crate::studio_trial::finished_feedback(self.was_trial) {
                    notes.push(note);
                }
                Finished {
                    title: "Export complete",
                    notes,
                    path: Some(path),
                    upload: None,
                }
            }
            Err(e) => Finished {
                title: if cancelled {
                    "Export stopped"
                } else {
                    "Export failed"
                },
                notes: vec![if cancelled {
                    "The partial file was removed".into()
                } else {
                    e.to_string()
                }],
                path: None,
                upload: None,
            },
        }
    }
}

/// The card left behind once an export ends.
pub(super) struct Finished {
    title: &'static str,
    notes: Vec<String>,
    path: Option<PathBuf>,
    upload: Option<mpsc::Receiver<String>>,
}

impl Finished {
    pub fn poll(&mut self) -> bool {
        let Some(note) = self.upload.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return false;
        };
        self.upload = None;
        self.notes.push(note);
        true
    }
}

impl Editor {
    fn export_to_clipboard(&mut self, _: &mut Tx) {
        self.menus.open = None;
        let Some(c) = &self.clip else { return };
        match reserve_copy_export_path(&c.model) {
            Some(path) => self.start_export(path, true),
            None => self.status = "Could not reserve a file for the export".into(),
        }
    }

    fn export_to_file(&mut self, tx: &mut Tx) {
        self.menus.open = None;
        let Some(c) = &mut self.clip else { return };
        c.pause();
        let suggested = c.model.export_path();
        let directory = crate::config::load_config().video_editor_export_dir(
            suggested
                .parent()
                .unwrap_or_else(|| std::path::Path::new("")),
        );
        let options = FileDialogOptions {
            title: "Export video".into(),
            directory: (!directory.as_os_str().is_empty()).then_some(directory),
            file_name: suggested
                .file_name()
                .map(|s| s.to_string_lossy().into_owned()),
            confirm_label: Some("Export".into()),
            ..Default::default()
        }
        .filter("MP4 video", &["mp4"]);
        tx.save_file(options, |s: &mut Editor, result, _: &mut Tx| match result {
            Ok(Some(path)) => s.start_export(path, false),
            Err(e) => s.status = format!("Export failed: {e}"),
            _ => {}
        });
    }

    fn start_export(&mut self, mut path: PathBuf, copy: bool) {
        if self.export.is_some() || self.loading.is_some() {
            return;
        }
        let (Some(c), Some(wake)) = (&self.clip, self.wake.clone()) else {
            return;
        };
        if c.custom_image.is_some() {
            return;
        }
        if !super::supported(&path) {
            path.set_extension("mp4");
        }
        // A clipboard export arrives with its own freshly reserved file.
        if !copy && path.symlink_metadata().is_ok() {
            self.status = "Choose a new file name to avoid replacing an existing file".into();
            return;
        }
        let mut model = c.model.clone();
        model.export_settings = c.output.settings();
        let progress = Arc::new(ExportProgress::new(0));
        model.export_progress = Some(progress.clone());
        let was_trial = crate::studio_entitlement::studio_access(
            crate::studio_entitlement::capabilities_for_video(&model),
        )
        .is_trial();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        self.finished = None;
        self.status.clear();
        self.export = Some(Job {
            cancel,
            progress,
            started: Instant::now(),
            copy,
            was_trial,
            worker: Some(thread::spawn(move || {
                let reserved = copy.then(|| path.clone());
                let result = ffmpeg::export_edited_to_cancellable(&model, path, Some(&flag));
                if let (Err(_), Some(reserved)) = (&result, reserved) {
                    let _ = std::fs::remove_file(reserved);
                }
                wake();
                result
            })),
        });
    }

    fn upload_export(&mut self, _: &mut Tx) {
        let (Some(done), Some(wake)) = (&mut self.finished, self.wake.clone()) else {
            return;
        };
        let (Some(path), None) = (done.path.clone(), &done.upload) else {
            return;
        };
        let config = crate::config::load_config();
        if crate::cloud::sign_in::needs_apexshot_sign_in(&config) {
            done.notes
                .push("Sign in to ApexShot in Settings, then upload again.".into());
            return;
        }
        if !crate::cloud::upload::is_configured(&config) {
            done.notes
                .push(crate::cloud::upload::not_configured_notification(&config).1);
            return;
        }
        done.upload = Some(super::background(wake, move || {
            let outcome = crate::cloud::upload::upload_file_with_notifications_without_clipboard(
                &config, &path,
            );
            match outcome.result {
                Ok(result) => {
                    if crate::utils::clipboard::copy_text_to_clipboard(&result.share_url).is_ok() {
                        format!("Link copied: {}", result.share_url)
                    } else {
                        result.share_url
                    }
                }
                Err(_) => "Upload failed".into(),
            }
        }));
    }

    fn with_export(&mut self, action: fn(&std::path::Path) -> Result<(), String>) {
        let Some(done) = &mut self.finished else {
            return;
        };
        let Some(path) = done.path.clone() else {
            return;
        };
        if let Err(e) = action(&path) {
            done.notes.push(e);
        }
    }
}

pub(super) fn sheet(s: &Editor, c: &Clip, t: &Theme) -> El {
    let output = c.output;
    let settings = output.settings();
    let frame = c.model.output_dimensions();
    let (width, height) = settings.dimensions(frame);
    let source_fps = c.model.metadata.export_frame_rate();
    let fps = settings.fps.map_or(source_fps, f64::from);
    let label = |text: &str| w::label(text, 12., 500., t.text_secondary);
    let note = |text: &str| w::label(text, 12., 400., t.text_muted);
    let allowed = s
        .codecs
        .map(|a| a.allows(settings.effective_codec(), settings.hardware));
    let hevc = s.codecs.is_some_and(|a| a.any_hevc());

    let mut codecs = vec![("H.264", Codec::H264)];
    if hevc {
        codecs.push(("HEVC", Codec::Hevc));
    }
    let tiers = [
        (QUALITY_CHOICES[0].1, 0),
        (QUALITY_CHOICES[1].1, 1),
        (QUALITY_CHOICES[2].1, 2),
        (QUALITY_CHOICES[3].1, 3),
    ];
    let seconds = c.model.content_end_seconds().max(0.0);
    let estimate = export_rate::export_seconds((width, height), fps, seconds)
        * if output.hardware { 0.35 } else { 1.0 };
    let summary = format!(
        "{width} × {height}  ·  {fps:.0} FPS  ·  ≈ {}  ·  ≈ {}",
        format_size(estimate_bytes(&c.model, &settings)),
        export_rate::format_duration(estimate)
    );
    let blocked = allowed == Some(false) || (allowed.is_none() && output.codec == Codec::Hevc);

    let mut body = col()
        .w_full()
        .gap(8.)
        .child(w::label("Export video", 15., 600., t.text))
        .child(label("Resolution"))
        .child(choices(
            "resolution",
            &[
                ("Original", None),
                ("720p", Some(720)),
                ("1080p", Some(1080)),
                ("4K", Some(2160)),
            ],
            output.resolution,
            |c, v| c.output.resolution = v,
            t,
        ))
        .child(label("Frame rate"))
        .child(choices(
            "frame-rate",
            &[
                ("Original", None),
                ("60", Some(60)),
                ("30", Some(30)),
                ("24", Some(24)),
            ],
            output.fps,
            |c, v| c.output.fps = v,
            t,
        ))
        .child(label("Codec"))
        .child(choices(
            "codec",
            &codecs,
            output.codec,
            |c, v| c.output.codec = v,
            t,
        ))
        .child(label("Quality"))
        .child(choices(
            "quality",
            &tiers,
            output.quality,
            |c, v| c.output.quality = v,
            t,
        ))
        .child(
            w::toggle_button("hardware", "Hardware acceleration", output.hardware, t)
                .help("Use the GPU encoder when one is available. Falls back to the CPU.")
                .on_press(|s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.output.hardware = !c.output.hardware;
                    }
                }),
        )
        .child(note(&summary));
    if blocked && allowed.is_some() {
        body = body.child(w::label(
            "This codec cannot encode on this machine",
            12.,
            500.,
            t.danger,
        ));
    }
    body.child(
        row()
            .w_full()
            .gap(6.)
            .child(
                w::text_button("export-copy", "Copy to clipboard", t, false)
                    .grow(1.)
                    .disabled(blocked)
                    .on_press(Editor::export_to_clipboard),
            )
            .child(
                w::text_button("export-file", "Export to file…", t, true)
                    .grow(1.)
                    .disabled(blocked)
                    .on_press(Editor::export_to_file),
            ),
    )
}

/// The modal progress and result card.
pub(super) fn card(s: &Editor, t: &Theme) -> Option<El> {
    let body = col()
        .key("export-card")
        .w(380.)
        .padding(18.)
        .gap(12.)
        .radius(12.)
        .fill(t.panel)
        .border(1., t.border)
        .on_press(|_: &mut Editor, _: &mut Tx| {});
    let body = if let Some(job) = &s.export {
        let (percent, phase, left) = job.snapshot();
        let title = match phase {
            _ if job.cancel.load(Ordering::Acquire) => "Stopping export…".to_owned(),
            ExportPhase::Preparing => "Preparing export…".to_owned(),
            ExportPhase::Encoding => format!("Exporting video  ·  {percent}%"),
            ExportPhase::RetryingSoftware => "Retrying on the software encoder…".to_owned(),
            ExportPhase::Finishing | ExportPhase::Finished => "Finishing…".to_owned(),
        };
        let timing = if left > 0 {
            format!("About {} left", export_rate::format_duration(left as f64))
        } else {
            "Estimating…".to_owned()
        };
        body.child(w::label(&title, 15., 600., t.text))
            .child(
                el().w_full().h(6.).radius(3.).fill(t.hover).child(
                    el().absolute(0., 0.)
                        .w_frac(percent.min(100) as f32 / 100.)
                        .h_full()
                        .radius(3.)
                        .fill(t.accent),
                ),
            )
            .child(w::label(&timing, 12., 400., t.text_muted))
            .child(
                w::text_button("export-stop", "Stop export", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(job) = &s.export {
                            job.cancel();
                        }
                    },
                ),
            )
    } else {
        let done = s.finished.as_ref()?;
        let mut body = body.child(w::label(done.title, 15., 600., t.text));
        for line in &done.notes {
            body = body.child(w::label(line, 12., 400., t.text_secondary).w_full().wrap());
        }
        if done.path.is_some() {
            body = body
                .child(
                    row()
                        .w_full()
                        .gap(6.)
                        .child(
                            w::text_button("show-files", "Show in Files", t, true)
                                .grow(1.)
                                .on_press(|s: &mut Editor, _: &mut Tx| {
                                    s.with_export(|path| {
                                        crate::utils::open::open_path(path.parent().unwrap_or(path))
                                    })
                                }),
                        )
                        .child(
                            w::text_button("open-export", "Open video", t, false)
                                .grow(1.)
                                .on_press(|s: &mut Editor, _: &mut Tx| {
                                    s.with_export(crate::utils::open::open_path)
                                }),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.)
                        .child(
                            w::text_button("copy-export", "Copy exported file", t, false)
                                .grow(1.)
                                .on_press(|s: &mut Editor, _: &mut Tx| {
                                    s.with_export(crate::utils::clipboard::copy_uri_to_clipboard)
                                }),
                        )
                        .child(
                            w::text_button(
                                "upload-export",
                                if done.upload.is_some() {
                                    "Uploading…"
                                } else {
                                    "Upload"
                                },
                                t,
                                false,
                            )
                            .grow(1.)
                            .on_press(Editor::upload_export),
                        ),
                );
        }
        body.child(
            w::text_button("export-close", "Back to editor", t, false)
                .on_press(|s: &mut Editor, _: &mut Tx| s.finished = None),
        )
    };
    Some(
        el().key("export-scrim")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .fill(Color::srgb(0).alpha(0.5))
            .center()
            .on_press(|_: &mut Editor, _: &mut Tx| {})
            .child(body),
    )
}
