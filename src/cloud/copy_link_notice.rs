//! The one result notification for a Quick Access upload.
//!
//! The card stays wordless beyond a brief result: the share link, the
//! remaining-quota lines and the copy outcome belong here. The notification is
//! posted after the card has verified the clipboard result, so it never claims
//! a copy that failed.
//!
//! The body travels over D-Bus and never through `notify-send`: a private
//! bearer link must not appear in another process's command line. There is
//! deliberately no process-argument fallback. If D-Bus is unavailable, the
//! link is still recoverable at the destination: ApexShot Cloud lists the
//! upload with a Copy link action in History, and an XBackBone server lists it
//! in its own gallery.

use std::time::Duration;

use super::limit_prompt::UploadHeadsUp;
use crate::utils::notify::Urgency;

/// The copied result's body: the link the summary says was copied, plus the
/// usage lines. The summary carries the copy outcome, so the body does not
/// repeat it.
pub fn success_body(url: &str, heads_up: Option<&UploadHeadsUp>) -> String {
    heads_up
        .map(|heads_up| heads_up.append_to(url))
        .unwrap_or_else(|| url.to_string())
}

/// The copy-failure body: the upload succeeded, the copy did not, and here is
/// the link that still needs to be recovered.
pub fn failure_body(url: &str, heads_up: Option<&UploadHeadsUp>) -> String {
    let base = format!("{}\n{url}", crate::i18n::t("Upload complete"));
    heads_up
        .map(|heads_up| heads_up.append_to(&base))
        .unwrap_or(base)
}

/// Post the single result notification after the clipboard attempt.
///
/// The delivery worker calls this; the D-Bus wait never touches the GTK
/// thread. Two attempts cover a momentarily unavailable notification server.
/// If it cannot be posted, the destination's own upload listing remains the
/// recovery path; see the module docs.
pub fn notify_result(url: &str, heads_up: Option<&UploadHeadsUp>, copied: bool) -> bool {
    let (summary, body, urgency) = if copied {
        (
            crate::i18n::t("Link copied"),
            success_body(url, heads_up),
            Urgency::Normal,
        )
    } else {
        (
            crate::i18n::t("Copy failed"),
            failure_body(url, heads_up),
            Urgency::Critical,
        )
    };
    for attempt in 0..2 {
        if crate::utils::notify::desktop_notification_dbus(&summary, &body, urgency) {
            return true;
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::upload::{CloudLimit, CloudLimitKind};

    fn heads_up() -> UploadHeadsUp {
        UploadHeadsUp {
            lines: vec!["9 of 10 free uploads used this month.".to_string()],
            cards: vec![CloudLimit {
                kind: CloudLimitKind::MonthlyUploads,
                message: String::new(),
                used: Some(9),
                max: Some(10),
                resets_at: None,
            }],
        }
    }

    #[test]
    fn a_copied_result_carries_the_link_and_the_usage_lines() {
        let body = success_body("https://cloud.example/s/abc", Some(&heads_up()));
        assert!(body.starts_with("https://cloud.example/s/abc"));
        assert!(body.contains("9 of 10 free uploads used this month."));
        assert!(
            !body.contains(crate::i18n::t("Link copied to clipboard").as_str()),
            "the summary already says the link was copied"
        );
        assert!(
            !body.contains("monthly_uploads"),
            "the structured limit card stays off the notification"
        );
    }

    #[test]
    fn a_copy_failure_says_the_upload_succeeded_and_keeps_the_link() {
        let body = failure_body("https://cloud.example/s/abc", Some(&heads_up()));
        assert_eq!(
            body,
            "Upload complete\nhttps://cloud.example/s/abc\n9 of 10 free uploads used this month."
        );
        assert!(
            !body.contains(crate::i18n::t("Link copied to clipboard").as_str()),
            "a failed copy must never claim the link is on the clipboard"
        );
    }

    #[test]
    fn a_link_without_usage_lines_stays_two_lines() {
        assert_eq!(
            failure_body("https://cloud.example/s/abc", None),
            "Upload complete\nhttps://cloud.example/s/abc"
        );
    }

    #[test]
    fn the_result_notice_uses_dbus_and_never_process_arguments() {
        let source = include_str!("copy_link_notice.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("desktop_notification_dbus"),
            "the body must travel over IPC"
        );
        assert!(
            !production.contains("Command::new") && !production.contains("std::process"),
            "a private link must never be passed as a process argument"
        );
    }

    #[test]
    fn the_result_notice_never_logs_the_link() {
        let source = include_str!("copy_link_notice.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production.contains("eprintln!"),
            "the link and its notification must not be logged"
        );
    }
}
