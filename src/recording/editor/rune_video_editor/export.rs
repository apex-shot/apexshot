//! The export sheet and the progress card, over the full editor's settings.
use super::{theme::Theme, widgets as w, Clip, Editor, VideoEditState};
use crate::capture::editor::rune_image_editor::{cloud_cards, icons::Icon, modal::ModalHost};
use crate::cloud::upload::{CloudLimit, UploadError};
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

    /// The passes after the encode report no progress of their own.
    pub fn finishing(&self, phase: ExportPhase) -> bool {
        matches!(phase, ExportPhase::Finishing | ExportPhase::Finished)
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

/// What an upload left behind: a line for the card, and any limit to raise.
/// The flag marks a limit that is close rather than reached.
pub(super) struct Uploaded {
    note: String,
    limits: Vec<(CloudLimit, bool)>,
}

/// The card left behind once an export ends.
pub(super) struct Finished {
    title: &'static str,
    notes: Vec<String>,
    path: Option<PathBuf>,
    upload: Option<mpsc::Receiver<Uploaded>>,
}

impl Finished {
    pub fn poll(&mut self) -> Option<Vec<(CloudLimit, bool)>> {
        let uploaded = self.upload.as_ref()?.try_recv().ok()?;
        self.upload = None;
        self.notes.push(uploaded.note);
        Some(uploaded.limits)
    }
}

impl Editor {
    fn export_to_clipboard(&mut self, _: &mut Tx) {
        self.menus.open = None;
        let Some(c) = &self.clip else { return };
        match reserve_copy_export_path(&c.model) {
            Some(path) => self.start_export(path, true),
            None => self.export_error("ApexShot could not reserve a file for the export."),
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
            Err(e) => s.export_error(format!("ApexShot could not export this recording.\n\n{e}")),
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
            self.export_error("Choose a new file name to avoid replacing an existing file.");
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
        // An update install waits for the export instead of ending it.
        #[cfg(target_os = "windows")]
        crate::update::open_windows::set_busy(true);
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

    pub(super) fn upload_export(&mut self, _: &mut Tx) {
        let (Some(done), Some(wake)) = (&mut self.finished, self.wake.clone()) else {
            return;
        };
        let (Some(path), None) = (done.path.clone(), &done.upload) else {
            return;
        };
        let config = crate::config::load_config();
        if crate::cloud::sign_in::needs_apexshot_sign_in(&config) {
            self.open_modal(cloud_cards::sign_in(|s: &mut Editor, tx| {
                s.upload_export(tx)
            }));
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
            let mut limits = Vec::new();
            let note = match outcome.result {
                Ok(result) => {
                    limits.extend(
                        outcome
                            .heads_up
                            .into_iter()
                            .flat_map(|heads_up| heads_up.cards)
                            .map(|limit| (limit, true)),
                    );
                    if crate::utils::clipboard::copy_text_to_clipboard(&result.share_url).is_ok() {
                        format!("Link copied: {}", result.share_url)
                    } else {
                        result.share_url
                    }
                }
                Err(UploadError::UpgradeRequired(limit)) => {
                    limits.push((limit, false));
                    "Upload failed".into()
                }
                Err(_) => "Upload failed".into(),
            };
            Uploaded { note, limits }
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

fn segments<T: Copy + PartialEq + 'static>(
    key: &'static str,
    title: &'static str,
    options: &[(&'static str, T)],
    current: T,
    set: fn(&mut Output, T),
    t: &Theme,
) -> El {
    let mut tray = w::segment_tray(key, t);
    for (i, &(name, value)) in options.iter().enumerate() {
        tray = tray.child(
            w::segment_button(format!("{key}-{i}"), name, value == current, t)
                .grow(1.)
                .center()
                .on_press(move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        set(&mut c.output, value);
                    }
                }),
        );
    }
    col()
        .w_full()
        .gap(6.)
        .child(w::label(title, 12., 500., t.text_secondary))
        .child(tray)
}

/// The export dialog, over a scrim.
pub(super) fn dialog(s: &Editor, c: &Clip, t: &Theme) -> El {
    let output = c.output;
    let settings = output.settings();
    let (width, height) = settings.dimensions(c.model.output_dimensions());
    let source_fps = c.model.metadata.export_frame_rate();
    let fps = settings.fps.map_or(source_fps, f64::from);
    let allowed = s
        .codecs
        .map(|a| a.allows(settings.effective_codec(), settings.hardware));
    let blocked = allowed == Some(false) || (allowed.is_none() && output.codec == Codec::Hevc);

    let mut codecs = vec![("H.264", Codec::H264)];
    if s.codecs.is_some_and(|a| a.any_hevc()) {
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
    let fact = |name: &str, value: String| {
        row()
            .w_full()
            .justify_between()
            .child(w::label(name, 12., 400., t.text_muted))
            .child(w::label(&value, 12., 500., t.text))
    };
    let format = if settings.effective_codec() == Codec::Hevc {
        "MP4 · HEVC"
    } else {
        "MP4 · H.264"
    };

    let mut body = col()
        .key("export-dialog")
        .role("dialog")
        .label("Export video")
        .w(460.)
        .padding(20.)
        .gap(14.)
        .radius(14.)
        .fill(t.panel)
        .border(1., t.border)
        .on_press(|_: &mut Editor, _: &mut Tx| {})
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(w::label("Export video", 17., 600., t.text))
                .child(
                    w::plain_icon_button("export-dismiss", Icon::Close, "Close", t)
                        .on_press(|s: &mut Editor, _: &mut Tx| s.menus.open = None),
                ),
        )
        .child(segments(
            "resolution",
            "Resolution",
            &[
                ("Original", None),
                ("720p", Some(720)),
                ("1080p", Some(1080)),
                ("4K", Some(2160)),
            ],
            output.resolution,
            |o, v| o.resolution = v,
            t,
        ))
        .child(
            row()
                .w_full()
                .gap(14.)
                .items_start()
                .child(
                    segments(
                        "frame-rate",
                        "Frame rate",
                        &[
                            ("Original", None),
                            ("60", Some(60)),
                            ("30", Some(30)),
                            ("24", Some(24)),
                        ],
                        output.fps,
                        |o, v| o.fps = v,
                        t,
                    )
                    .grow(1.6)
                    .w(0.),
                )
                .child(
                    segments(
                        "codec",
                        "Codec",
                        &codecs,
                        output.codec,
                        |o, v| o.codec = v,
                        t,
                    )
                    .grow(1.)
                    .w(0.),
                ),
        )
        .child(segments(
            "quality",
            "Quality",
            &tiers,
            output.quality,
            |o, v| o.quality = v,
            t,
        ))
        .child(
            w::label(QUALITY_CHOICES[output.quality].2, 12., 400., t.text_muted)
                .w_full()
                .wrap(),
        )
        .child(
            w::toggle_button("hardware", "Hardware acceleration", output.hardware, t)
                .help("Use the GPU encoder when one is available. Falls back to the CPU.")
                .on_press(|s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.output.hardware = !c.output.hardware;
                    }
                }),
        )
        .child(w::group_divider(t))
        .child(
            col()
                .w_full()
                .gap(6.)
                .child(fact("Output", format!("{width} × {height} · {fps:.0} FPS")))
                .child(fact("Format", format.into()))
                .child(fact(
                    "Estimated size",
                    format!("≈ {}", format_size(estimate_bytes(&c.model, &settings))),
                ))
                .child(fact(
                    "Export time",
                    format!("≈ {}", export_rate::format_duration(estimate)),
                )),
        );
    if allowed == Some(false) {
        body = body.child(w::label(
            "This codec cannot encode on this machine",
            12.,
            500.,
            t.danger,
        ));
    }
    let body = body.child(
        row()
            .w_full()
            .gap(8.)
            .justify_between()
            .child(
                w::text_button("export-copy", "Copy to clipboard", t, false)
                    .h(34.)
                    .disabled(blocked)
                    .on_press(Editor::export_to_clipboard),
            )
            .child(
                w::text_button("export-file", "Export to file…", t, true)
                    .h(34.)
                    .disabled(blocked)
                    .on_press(Editor::export_to_file),
            ),
    );
    el().key("export-dialog-scrim")
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .fill(Color::srgb(0).alpha(0.5))
        .center()
        .on_press(|s: &mut Editor, _: &mut Tx| s.menus.open = None)
        .child(body)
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
            ExportPhase::Finishing | ExportPhase::Finished => {
                if s.clip.as_ref().is_some_and(|c| c.camera.model.has_track()) {
                    "Adding the camera…".to_owned()
                } else {
                    "Finishing…".to_owned()
                }
            }
        };
        let timing = if job.finishing(phase) {
            "Still working…".to_owned()
        } else if left > 0 {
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
