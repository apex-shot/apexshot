//! Share and Copy, run off the UI thread and reported by the result card or a
//! desktop notification.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::modal::{self, ModalHost};
use super::motion::export;
use super::{cloud_cards, Report, RuneImageEditorState};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::upscale::SourceUpscale;
use crate::i18n::t;
use crate::utils::notify::{desktop_notification, desktop_notification_important};

/// Runs `work` on a thread unless the same action is still running.
fn once_at_a_time(busy: &Arc<AtomicBool>, work: impl FnOnce() + Send + 'static) {
    if busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let busy = busy.clone();
    std::thread::spawn(move || {
        work();
        busy.store(false, Ordering::SeqCst);
    });
}

fn copy(state: &EditorState) -> Result<(), String> {
    let directory = crate::capture::unsaved::UnsavedCaptureStore::app_owned()
        .dir()
        .to_path_buf();
    let config = crate::config::load_config().sanitized();
    let mode = crate::utils::clipboard::ScreenshotClipboardMode::from_config_value(
        &config.adv_clipboard_mode,
    );
    let path = crate::capture::editor::io_ops::save_clipboard_image(&directory, state)
        .map_err(|error| error.to_string())?;
    let result = crate::utils::clipboard::copy_screenshot_with_mode(&path, mode);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

impl RuneImageEditorState {
    pub(super) fn copy_image(&mut self) {
        self.finish_typing();
        let Some((capabilities, snapshot)) = self
            .editor
            .as_ref()
            .map(|editor| (editor.studio_capabilities(), editor.export_snapshot()))
        else {
            return;
        };
        if !self.studio_gate(capabilities, |s, _| s.copy_image(), None) {
            return;
        }
        let access = crate::studio_entitlement::studio_access(capabilities);
        let was_trial = access.is_trial();
        once_at_a_time(&self.copy_busy, move || match copy(&snapshot()) {
            Ok(()) => {
                crate::studio_entitlement::finish_trial_export(access);
                let body = crate::studio_trial::finished_feedback(was_trial).unwrap_or_default();
                desktop_notification(&t("Copied"), &body);
            }
            Err(error) => desktop_notification_important(&t("Copy failed"), &error),
        });
    }

    pub(super) fn share_image(&mut self) {
        self.finish_typing();
        let Some((capabilities, snapshot)) = self
            .export_capabilities()
            .zip(self.editor.as_ref().map(|editor| editor.export_snapshot()))
        else {
            return;
        };
        // Motion shares the video it would export.
        let motion = self.video_project();
        let prefers_dark = self.forced_dark.unwrap_or(true);
        if !self.studio_gate(capabilities, |s, _| s.share_image(), None) {
            return;
        }
        let config = crate::config::load_config();
        if crate::cloud::sign_in::needs_apexshot_sign_in(&config) {
            self.open_modal(cloud_cards::sign_in(|s: &mut Self, _| s.share_image()));
            return;
        }
        if !crate::cloud::upload::is_configured(&config) {
            let (title, body) = crate::cloud::upload::not_configured_notification(&config);
            desktop_notification_important(&title, &body);
            return;
        }
        if self.share_busy.load(Ordering::SeqCst) {
            return;
        }
        let access = crate::studio_entitlement::studio_access(capabilities);
        let name = self
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_os_string())
            .unwrap_or_else(|| "upload.png".into());
        let name = match &motion {
            Some(_) => std::path::Path::new(&name)
                .with_extension("mp4")
                .into_os_string(),
            None => name,
        };
        let sender = self.reports.send.clone();
        let waker = self.waker.clone();
        let busy = self.share_busy.clone();
        busy.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            let directory = dirs::cache_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("apexshot")
                .join("upload-snapshots")
                .join(format!("rune-{}", std::process::id()));
            let file = directory.join(name);
            let prepared = std::fs::create_dir_all(&directory)
                .map_err(|error| error.to_string())
                .and_then(|()| match &motion {
                    Some(motion) => {
                        export::write(snapshot(), motion, SourceUpscale::Off, prefers_dark, &file)
                            .map(|_| ())
                    }
                    None => snapshot()
                        .to_final_image()
                        .and_then(|image| {
                            crate::capture::editor::io_ops::save_edited_image_snapshot(&file, image)
                        })
                        .map_err(|error| error.to_string()),
                });
            let mut reports = Vec::new();
            match prepared {
                Ok(()) => {
                    let outcome =
                        crate::cloud::upload::upload_file_with_notifications_without_clipboard(
                            &config, &file,
                        );
                    let near = outcome.heads_up.map(|heads_up| heads_up.cards);
                    if let Err(crate::cloud::upload::UploadError::UpgradeRequired(limit)) =
                        &outcome.result
                    {
                        reports.push(Report::Limit(limit.clone(), false));
                    }
                    if let Ok(result) = outcome.result {
                        let remaining = crate::studio_entitlement::finish_trial_export(access);
                        let copied =
                            crate::utils::clipboard::copy_text_to_clipboard(&result.share_url)
                                .is_ok();
                        reports.push(Report::Card(modal::OutputModal {
                            title: if copied {
                                t("Link copied")
                            } else {
                                t("Upload complete")
                            },
                            detail: result.share_url.clone(),
                            remaining,
                            action_label: t("Copy link"),
                            action: modal::OutputAction::CopyLink(result.share_url),
                        }));
                        reports.extend(
                            near.into_iter()
                                .flatten()
                                .map(|limit| Report::Limit(limit, true)),
                        );
                    }
                }
                Err(error) => desktop_notification_important(&t("Upload failed"), &error),
            }
            let _ = std::fs::remove_dir_all(&directory);
            // Free the button before the report that redraws it arrives.
            busy.store(false, Ordering::SeqCst);
            if reports.is_empty() {
                reports.push(Report::Done);
            }
            for report in reports {
                let _ = sender.send(report);
            }
            if let Some(waker) = waker {
                waker();
            }
        });
    }
}
