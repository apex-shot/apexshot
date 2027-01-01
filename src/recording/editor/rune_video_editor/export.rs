//! The export sheet and the progress card, over the full editor's settings.
use super::{theme::Theme, widgets as w, Clip, Editor, VideoEditState};
use crate::capture::editor::rune_image_editor::{cloud_cards, icons::Icon, modal::ModalHost};
use crate::cloud::upload::{CloudLimit, UploadError, UploadOutcome};
use crate::i18n::{t as tr, tfmt};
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
use crate::rune_ui::card::{self as cards, Action, Card, Feature};
use crate::rune_ui::{button, Icon as Mark};
use rune::{col, el, row, Color, El, FileDialogOptions, Tx, Waker};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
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
                    upload: Upload::Idle,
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
                upload: Upload::Idle,
            },
        }
    }
}

/// What an upload came to.
pub(super) struct Uploaded {
    /// The share link, or why there is none.
    link: Result<String, String>,
    copied: bool,
    /// Lines about the account's Cloud usage.
    usage: Vec<String>,
    /// Limits to raise; the flag marks one that is close rather than reached.
    limits: Vec<(CloudLimit, bool)>,
}

impl Uploaded {
    fn new(outcome: UploadOutcome) -> Self {
        let mut usage = Vec::new();
        let mut limits = Vec::new();
        if let Some(heads_up) = outcome.heads_up {
            usage = heads_up.lines;
            limits.extend(heads_up.cards.into_iter().map(|limit| (limit, true)));
        }
        let link = match outcome.result {
            Ok(result) => Ok(result.share_url),
            Err(error) => {
                let reason = error.to_string();
                if let UploadError::UpgradeRequired(limit) = error {
                    limits.push((limit, false));
                }
                Err(reason)
            }
        };
        let copied = link
            .as_ref()
            .is_ok_and(|url| crate::utils::clipboard::copy_text_to_clipboard(url).is_ok());
        Self {
            link,
            copied,
            usage,
            limits,
        }
    }

    /// Nobody is left looking at the card, so the desktop says it instead.
    fn notify(&self) {
        let (title, body) = match &self.link {
            Ok(url) => (tr("Upload complete"), url),
            Err(reason) => (tr("Upload failed"), reason),
        };
        crate::utils::notify::desktop_notification(&title, body);
    }
}

#[derive(Default)]
struct Sent {
    bytes: AtomicU64,
    total: AtomicU64,
}

impl Sent {
    /// Held below 100 until the upload says it is done.
    fn percent(&self) -> u32 {
        let total = self.total.load(Ordering::Relaxed).max(1);
        (self.bytes.load(Ordering::Relaxed) * 100 / total).min(99) as u32
    }
}

enum Upload {
    Idle,
    Running {
        sent: Arc<Sent>,
        /// The percentage the card was last drawn at.
        shown: u32,
        result: mpsc::Receiver<Uploaded>,
    },
    Done {
        url: String,
        copied: bool,
        usage: Vec<String>,
    },
    Failed(String),
}

/// The card left behind once an export ends.
pub(super) struct Finished {
    title: &'static str,
    notes: Vec<String>,
    path: Option<PathBuf>,
    upload: Upload,
}

impl Finished {
    /// Take in upload news. Returns whether the card changed, and any limits to
    /// raise.
    pub fn poll(&mut self) -> (bool, Vec<(CloudLimit, bool)>) {
        let Upload::Running {
            sent,
            shown,
            result,
        } = &mut self.upload
        else {
            return (false, Vec::new());
        };
        let done = match result.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => {
                let percent = sent.percent();
                let moved = std::mem::replace(shown, percent) != percent;
                return (moved, Vec::new());
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.upload = Upload::Failed(tr("ApexShot lost contact with the upload worker."));
                return (true, Vec::new());
            }
        };
        self.upload = match done.link {
            Ok(url) => Upload::Done {
                url,
                copied: done.copied,
                usage: done.usage,
            },
            Err(reason) => Upload::Failed(reason),
        };
        (true, done.limits)
    }
}

/// Export to `path`. A file already there is replaced only once the new one is
/// complete, so a failed or stopped export leaves it as it was.
fn export_replacing(
    model: &VideoEditState,
    path: PathBuf,
    cancel: &AtomicBool,
) -> anyhow::Result<PathBuf> {
    let export = |to| ffmpeg::export_edited_to_cancellable(model, to, Some(cancel));
    if path.symlink_metadata().is_err() {
        return export(path);
    }
    ffmpeg::ensure_export_destination_is_distinct(model, &path)?;
    // Write through a link, as writing in place would.
    let target = if path.is_symlink() {
        std::fs::canonicalize(&path)?
    } else {
        path.clone()
    };
    let partial = target.with_extension(format!("partial-{}.mp4", std::process::id()));
    // A folder shared through a portal may allow no file beside the chosen one.
    if std::fs::File::create_new(&partial).is_err() {
        return export(path);
    }
    if let Err(error) = export(partial.clone()) {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, &target)
        .or_else(|_| std::fs::copy(&partial, &target).and_then(|_| std::fs::remove_file(&partial)))
        .map_err(|error| {
            anyhow::anyhow!(
                "Could not replace {}: {error}. The export is at {}",
                target.display(),
                partial.display()
            )
        })?;
    Ok(path)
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
        // The save dialog asked about replacing the name it returned, not one
        // given the extension here.
        if !super::supported(&path) {
            path.set_extension("mp4");
            if path.symlink_metadata().is_ok() {
                self.export_error("Choose a new file name to avoid replacing an existing file.");
                return;
            }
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
                // A clipboard export arrives with its own freshly reserved file.
                let result = if copy {
                    ffmpeg::export_edited_to_cancellable(&model, path.clone(), Some(&flag))
                        .inspect_err(|_| {
                            let _ = std::fs::remove_file(&path);
                        })
                } else {
                    export_replacing(&model, path, &flag)
                };
                wake();
                result
            })),
        });
    }

    pub(super) fn upload_export(&mut self, _: &mut Tx) {
        let (Some(done), Some(wake)) = (&mut self.finished, self.wake.clone()) else {
            return;
        };
        let (Some(path), false) = (
            done.path.clone(),
            matches!(done.upload, Upload::Running { .. }),
        ) else {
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
            done.upload =
                Upload::Failed(crate::cloud::upload::not_configured_notification(&config).1);
            return;
        }
        let sent = Arc::new(Sent::default());
        sent.total.store(
            std::fs::metadata(&path).map_or(0, |m| m.len()),
            Ordering::Relaxed,
        );
        let (send, result) = mpsc::channel();
        let report = sent.clone();
        thread::spawn(move || {
            let shown = AtomicU32::new(0);
            let outcome = crate::cloud::upload::upload_file_with_progress_and_heads_up(
                &config,
                &path,
                &|bytes, total| {
                    report.bytes.store(bytes, Ordering::Relaxed);
                    report.total.store(total, Ordering::Relaxed);
                    let percent = report.percent();
                    if shown.swap(percent, Ordering::Relaxed) != percent {
                        wake();
                    }
                },
            );
            match send.send(Uploaded::new(outcome)) {
                Ok(()) => wake(),
                Err(mpsc::SendError(dismissed)) => dismissed.notify(),
            }
        });
        done.upload = Upload::Running {
            sent,
            shown: 0,
            result,
        };
    }

    fn with_link(&mut self, action: fn(&str) -> Result<(), String>) {
        let Some(done) = &mut self.finished else {
            return;
        };
        let Upload::Done { url, copied, .. } = &mut done.upload else {
            return;
        };
        match action(url) {
            Ok(()) => *copied = true,
            Err(e) => done.notes.push(e),
        }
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
        .border(1., t.border_strong)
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
    // One full-width action over a quiet one, as the cards have them.
    let body = body.child(
        col()
            .w_full()
            .gap(4.)
            .child(
                button("export-file", "Export to file…", true, !blocked, t)
                    .w_full()
                    .h(38.)
                    .radius(10.)
                    .on_press(Editor::export_to_file),
            )
            .child(
                button("export-copy", "Copy to clipboard", false, !blocked, t)
                    .w_full()
                    .fill(Color::TRANSPARENT)
                    .hover_fill(t.hover)
                    .on_press(Editor::export_to_clipboard),
            ),
    );
    el().key("export-dialog-scrim")
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .fill(Color::srgb(0).alpha(0.5))
        .center()
        .on_press(|s: &mut Editor, _: &mut Tx| s.menus.open = None)
        .child(body)
}

/// What a press on the progress or result card does.
fn press(s: &mut Editor, id: &str, tx: &mut Tx) {
    match id {
        "export-stop" => {
            if let Some(job) = &s.export {
                job.cancel();
            }
        }
        "show-files" => {
            s.with_export(|path| crate::utils::open::open_path(path.parent().unwrap_or(path)))
        }
        "open-export" => s.with_export(crate::utils::open::open_path),
        "copy-export" => s.with_export(crate::utils::clipboard::copy_uri_to_clipboard),
        "upload-export" => s.upload_export(tx),
        "copy-link" => s.with_link(|url| {
            crate::utils::clipboard::copy_text_to_clipboard(url).map_err(|e| e.to_string())
        }),
        "open-link" => {
            s.with_link(|url| crate::utils::open::open_url(url).map_err(|e| e.to_string()))
        }
        // Back to the editor, and the close button.
        _ => s.finished = None,
    }
}

fn wired(id: &'static str, button: El) -> El {
    button.on_press(move |s: &mut Editor, tx: &mut Tx| press(s, id, tx))
}

/// The export as it runs.
fn running(job: &Job, camera: bool, t: &Theme) -> Card {
    let (percent, phase, left) = job.snapshot();
    let title = match phase {
        _ if job.cancel.load(Ordering::Acquire) => "Stopping export…",
        ExportPhase::Preparing => "Preparing export…",
        ExportPhase::Encoding => "Exporting video",
        ExportPhase::RetryingSoftware => "Retrying on the software encoder…",
        ExportPhase::Finishing | ExportPhase::Finished if camera => "Adding the camera…",
        ExportPhase::Finishing | ExportPhase::Finished => "Finishing…",
    };
    let timing = if job.finishing(phase) {
        "Still working…".to_owned()
    } else if left > 0 {
        format!("About {} left", export_rate::format_duration(left as f64))
    } else {
        "Estimating…".to_owned()
    };
    let mut card = Card::new(Feature::App, Mark::Export, title.into(), String::new());
    card.compact = true;
    card.closable = false;
    card.extra = Some(cards::progress(
        t,
        Feature::App,
        percent.min(100) as f32 / 100.0,
        timing,
        format!("{percent}%"),
    ));
    card.others = vec![Action::new("export-stop", "Stop export".into())];
    card
}

/// What the export came to, and what to do with the file.
fn finished(done: &Finished, t: &Theme) -> Card {
    let (feature, mark, title) = match &done.upload {
        Upload::Running { .. } => (Feature::App, Mark::Export, tr("Uploading video")),
        Upload::Done { .. } => (Feature::Success, Mark::Connected, tr("Upload complete")),
        Upload::Failed(_) => (Feature::Failure, Mark::Failed, tr("Upload failed")),
        Upload::Idle => match done.title {
            "Export complete" => (Feature::Success, Mark::Connected, done.title.into()),
            "Export failed" => (Feature::Failure, Mark::Failed, done.title.into()),
            _ => (Feature::App, Mark::Export, done.title.into()),
        },
    };
    // The link or the reason leads; what the export made follows.
    let mut lines = match &done.upload {
        Upload::Done { url, copied, usage } => {
            let mut lines = vec![url.clone()];
            if *copied {
                lines.push(tr("Link copied to clipboard"));
            }
            lines.extend(usage.iter().cloned());
            lines
        }
        Upload::Failed(reason) => vec![reason.clone()],
        Upload::Idle | Upload::Running { .. } => Vec::new(),
    };
    lines.extend(done.notes.iter().cloned());
    let mut lines = lines.into_iter();
    let mut card = Card::new(feature, mark, title, lines.next().unwrap_or_default());
    card.compact = true;
    card.notes = lines.collect();
    let back = Action::new("export-close", "Back to editor".into());
    if done.path.is_none() {
        card.main = Some(back);
        return card;
    }
    let beside = |id: &'static str, label: &str, enabled: bool| {
        let file = button(id, label, false, enabled, t)
            .h(34.0)
            .grow(1.0)
            .w(0.0);
        if enabled {
            wired(id, file)
        } else {
            file
        }
    };
    let mut actions =
        row()
            .w_full()
            .pt(8.0)
            .gap(8.0)
            .child(beside("open-export", "Open video", true));
    actions = match &done.upload {
        Upload::Idle => actions.child(beside("upload-export", &tr("Upload"), true)),
        Upload::Running { .. } => actions.child(beside("upload-export", &tr("Uploading…"), false)),
        Upload::Failed(_) => actions.child(beside("upload-export", &tr("Try again"), true)),
        Upload::Done { .. } => actions
            .child(beside("copy-link", &tr("Copy link"), true))
            .child(beside("open-link", &tr("Open link"), true)),
    };
    let mut extra = col().w_full();
    if let Upload::Running { sent, .. } = &done.upload {
        let (bytes, total) = (
            sent.bytes.load(Ordering::Relaxed),
            sent.total.load(Ordering::Relaxed),
        );
        let percent = sent.percent();
        extra = extra.child(cards::progress(
            t,
            Feature::App,
            percent as f32 / 100.0,
            tfmt(
                "{sent} of {total}",
                &[
                    ("sent", &format_size(bytes)),
                    ("total", &format_size(total)),
                ],
            ),
            format!("{percent}%"),
        ));
    }
    card.extra = Some(extra.child(actions));
    card.main = Some(Action::new("show-files", "Show in Files".into()));
    card.others = vec![
        Action::new("copy-export", "Copy exported file".into()),
        back,
    ];
    card
}

/// The modal progress and result card.
pub(super) fn card(s: &Editor, t: &Theme) -> Option<El> {
    let content = match &s.export {
        Some(job) => {
            let camera = s.clip.as_ref().is_some_and(|c| c.camera.model.has_track());
            running(job, camera, t)
        }
        None => finished(s.finished.as_ref()?, t),
    };
    Some(
        el().key("export-scrim")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .fill(Color::srgb(0).alpha(0.55))
            .center()
            .on_press(|_: &mut Editor, _: &mut Tx| {})
            .child(cards::over(t, "export-card", content, wired)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::upload::{CloudLimitKind, UploadResult};
    use crate::recording::editor::VideoMetadata;
    use rune::{Env, Runtime};

    #[test]
    fn a_confirmed_file_is_replaced_only_by_a_finished_export() {
        let folder = std::env::temp_dir().join(format!("apexshot-replace-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let source = folder.join("source.mp4");
        let made = ffmpeg::ffmpeg_command()
            .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x240:rate=30:duration=1")
            .args(["-pix_fmt", "yuv420p"])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            assert!(std::env::var_os("APEXSHOT_REQUIRE_MEDIA_TESTS").is_none());
            return;
        }
        let model = VideoEditState::new(ffmpeg::probe_metadata(&source).unwrap());
        let out = folder.join("out.mp4");
        std::fs::write(&out, b"the last export").unwrap();
        let running = AtomicBool::new(false);
        let left_behind = || std::fs::read_dir(&folder).unwrap().count() > 2;

        // A stopped export leaves the old file.
        let stopped = AtomicBool::new(true);
        assert!(export_replacing(&model, out.clone(), &stopped).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"the last export");

        // So does a failing one.
        let broken = folder.join("broken.mp4");
        std::fs::write(&broken, b"not a video").unwrap();
        let unreadable = VideoEditState::new(VideoMetadata {
            path: broken.clone(),
            ..model.metadata.clone()
        });
        assert!(export_replacing(&unreadable, out.clone(), &running).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"the last export");
        std::fs::remove_file(broken).unwrap();
        assert!(!left_behind());

        assert_eq!(
            export_replacing(&model, out.clone(), &running).unwrap(),
            out
        );
        assert!(ffmpeg::probe_metadata(&out).is_ok());
        assert!(!left_behind());

        // The recording itself is never a destination.
        let before = std::fs::read(&source).unwrap();
        assert!(export_replacing(&model, source.clone(), &running).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), before);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn outcome(result: Result<UploadResult, UploadError>) -> UploadOutcome {
        UploadOutcome {
            result,
            heads_up: None,
            copied: false,
        }
    }

    #[test]
    fn a_failed_upload_says_why_and_offers_another_try_then_the_link() {
        let (send, result) = mpsc::channel();
        let sent = Arc::new(Sent::default());
        let state = Editor {
            finished: Some(Finished {
                title: "Export complete",
                notes: vec!["1 MB".into()],
                path: Some("out.mp4".into()),
                upload: Upload::Running {
                    sent: sent.clone(),
                    shown: 0,
                    result,
                },
            }),
            ..Default::default()
        };
        fn view(s: &Editor, cx: &mut rune::Cx<Editor>) -> El {
            cx.reduced_motion(true);
            let t = crate::capture::editor::rune_image_editor::theme::theme(true);
            el().size(600.0, 600.0).children(card(s, &t))
        }
        let mut rt = Runtime::new(state, view, (600.0, 600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.find("upload-export").is_some());
        assert!(rt.find("progress").is_some());

        sent.total.store(200, Ordering::Relaxed);
        sent.bytes.store(100, Ordering::Relaxed);
        let done = rt.state.finished.as_mut().unwrap();
        assert!(done.poll().0, "progress redraws the card");
        assert!(!done.poll().0);

        let limit = CloudLimit {
            kind: CloudLimitKind::Storage,
            message: "Cloud storage is full".into(),
            used: None,
            max: None,
            resets_at: None,
        };
        send.send(Uploaded::new(outcome(Err(UploadError::UpgradeRequired(
            limit.clone(),
        )))))
        .unwrap();
        let (news, limits) = done.poll();
        assert!(news);
        assert_eq!(limits, [(limit, false)]);
        assert!(matches!(
            &done.upload,
            Upload::Failed(reason) if reason.contains("Cloud storage is full")
        ));
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("progress").is_none());
        assert!(rt.find("upload-export").is_some(), "retry");
        assert!(rt.find("copy-link").is_none());

        rt.state.finished.as_mut().unwrap().upload = Upload::Done {
            url: "https://example.test/v/1".into(),
            copied: true,
            usage: Vec::new(),
        };
        rt.invalidate();
        rt.frame(0.032);
        assert!(rt.find("upload-export").is_none());
        for key in ["open-export", "copy-link", "open-link"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
    }
}
