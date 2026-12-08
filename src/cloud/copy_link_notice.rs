//! The one result notification for a Quick Access upload.
//!
//! The card stays wordless beyond a brief result: the share link, the
//! remaining-quota lines and the copy outcome belong here. The notification is
//! posted after the card has verified the clipboard result, so it never claims
//! a copy that failed.
//!
//! A card started by the daemon hands the result over instead of posting it:
//! the card exits after a successful upload, and the notification server
//! destroys a notification as soon as the process that posted it leaves the
//! bus. The daemon is long-lived, so the banner stays.
//!
//! The body travels over D-Bus and never through `notify-send`: a private
//! bearer link must not appear in another process's command line. There is
//! deliberately no process-argument fallback. If D-Bus is unavailable, the
//! link is still recoverable at the destination: ApexShot Cloud lists the
//! upload with a Copy link action in History, and an XBackBone server lists it
//! in its own gallery.

use std::io::{IsTerminal, Write as _};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::limit_prompt::UploadHeadsUp;
use crate::utils::notify::Urgency;

/// How long the card waits for the daemon's answer before posting the
/// notification itself. A daemon that is reading answers within the D-Bus
/// call; this only bounds one that stopped.
const UPLOAD_NOTICE_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// A finished upload's result, handed to the daemon so the long-lived process
/// posts the notification: the notification server drops a notification when
/// the process that posted it exits, and the card closes after an upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadNotice {
    pub url: String,
    pub lines: Vec<String>,
    pub copied: bool,
}

impl UploadNotice {
    /// The stdout line that carries this result. JSON escapes any newline a
    /// usage line holds, so the daemon reads exactly one line.
    pub fn line(&self) -> String {
        format!(
            "{}\t{}",
            crate::preview_launch::PREVIEW_UPLOAD_NOTICE_SIGNAL,
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    /// The result in a line's JSON payload, or `None` when it is malformed.
    pub fn parse(payload: &str) -> Option<Self> {
        serde_json::from_str(payload.trim()).ok()
    }
}

/// The one relay waiting for the daemon's answer.
static UPLOAD_NOTICE_REPLY: Mutex<Option<Sender<bool>>> = Mutex::new(None);

/// Ask the daemon to post this result, giving up after a short wait.
///
/// Returns `false` when this card must post the notification itself: it was
/// not started by a daemon that reads the protocol, stdout is a terminal, the
/// line could not be written, the answer never came, or the daemon could not
/// post it. The line carries the link, so it is only ever written to the pipe
/// and never logged.
pub fn relay_result_to_daemon(url: &str, heads_up: Option<&UploadHeadsUp>, copied: bool) -> bool {
    if std::env::var(crate::preview_launch::PREVIEW_NOTICE_ENV).as_deref() != Ok("1")
        || std::io::stdout().is_terminal()
    {
        return false;
    }
    let notice = UploadNotice {
        url: url.to_string(),
        lines: heads_up
            .map(|heads_up| heads_up.lines.clone())
            .unwrap_or_default(),
        copied,
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    *UPLOAD_NOTICE_REPLY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sender);

    let written = {
        let mut stdout = std::io::stdout();
        writeln!(stdout, "{}", notice.line())
            .and_then(|()| stdout.flush())
            .is_ok()
    };
    let accepted = written
        && receiver
            .recv_timeout(UPLOAD_NOTICE_REPLY_TIMEOUT)
            .unwrap_or(false);

    *UPLOAD_NOTICE_REPLY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    accepted
}

/// Hand the daemon's answer to the relay waiting on it. Returns `false` when no
/// relay is waiting, so a late or repeated line is simply ignored.
pub fn deliver_upload_notice_reply(accepted: bool) -> bool {
    UPLOAD_NOTICE_REPLY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
        .is_some_and(|sender| sender.send(accepted).is_ok())
}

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
    fn an_upload_notice_round_trips_on_one_line() {
        let notice = UploadNotice {
            url: "https://cloud.example/s/abc".to_string(),
            lines: vec!["first line\nsecond line".to_string()],
            copied: false,
        };
        let line = notice.line();
        assert!(!line.contains('\n'), "the daemon reads one line per notice");
        let payload = line
            .split_once('\t')
            .map(|(_, payload)| payload)
            .expect("the line keeps its signal and payload apart");
        assert_eq!(UploadNotice::parse(payload), Some(notice));
        assert_eq!(UploadNotice::parse("{not json"), None);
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
