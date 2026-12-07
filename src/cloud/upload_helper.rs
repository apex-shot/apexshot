//! The upload child a Quick Access card supervises.
//!
//! A blocking request inside the card's own process cannot be cancelled: an
//! atomic flag reaches the socket only between reads. The explicit upload
//! therefore runs in this process, which the card starts as
//! `apexshot upload-internal <path>`. The card reads this process's stdout for
//! progress and kills the process to cancel, so cancellation closes the
//! connection instead of merely hiding the card.
//!
//! The child sends no desktop notification, never touches GTK and never copies
//! the link: the card owns the visible result and starts the persistent copy
//! only after it has accepted this child's `done` line as current. The link
//! appears only in that payload on stdout and is never logged.
//!
//! The line protocol is `progress <sent> <total>`, `done <json>` and
//! `failed <json>`. A successful `done` carries the usage heads-up with it, so
//! the completion notification can include the remaining-use lines without a
//! later line racing the result. JSON payloads carry no credentials.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::limit_prompt::UploadHeadsUp;
use super::upload::{CloudLimit, CloudLimitKind, UploadError};

pub const PROGRESS_LINE: &str = "progress";
pub const DONE_LINE: &str = "done";
pub const FAILED_LINE: &str = "failed";

/// One line the upload child reports to the card supervising it.
#[derive(Debug, PartialEq, Eq)]
pub enum UploadEvent {
    Progress {
        sent: u64,
        total: u64,
    },
    Done {
        url: String,
        heads_up: Option<UploadHeadsUp>,
    },
    Failed {
        error: String,
        limit: Option<CloudLimit>,
    },
}

#[derive(Deserialize, Serialize)]
struct DonePayload {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heads_up: Option<HeadsUpPayload>,
}

#[derive(Deserialize, Serialize)]
struct FailedPayload {
    error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<LimitPayload>,
}

#[derive(Deserialize, Serialize)]
struct LimitPayload {
    kind: String,
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resets_at: Option<String>,
}

impl From<&CloudLimit> for LimitPayload {
    fn from(limit: &CloudLimit) -> Self {
        Self {
            kind: limit.kind.as_arg().to_string(),
            message: limit.message.clone(),
            used: limit.used,
            max: limit.max,
            resets_at: limit.resets_at.clone(),
        }
    }
}

impl LimitPayload {
    fn into_limit(self) -> CloudLimit {
        CloudLimit {
            kind: CloudLimitKind::from_arg(&self.kind).unwrap_or(CloudLimitKind::Other),
            message: self.message,
            used: self.used,
            max: self.max,
            resets_at: self.resets_at,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct HeadsUpPayload {
    #[serde(default)]
    lines: Vec<String>,
    #[serde(default)]
    cards: Vec<LimitPayload>,
}

impl From<&UploadHeadsUp> for HeadsUpPayload {
    fn from(heads_up: &UploadHeadsUp) -> Self {
        Self {
            lines: heads_up.lines.clone(),
            cards: heads_up.cards.iter().map(LimitPayload::from).collect(),
        }
    }
}

impl HeadsUpPayload {
    fn into_heads_up(self) -> UploadHeadsUp {
        UploadHeadsUp {
            lines: self.lines,
            cards: self
                .cards
                .into_iter()
                .map(LimitPayload::into_limit)
                .collect(),
        }
    }
}

/// Read one protocol line, ignoring anything else the child wrote.
pub fn parse_line(line: &str) -> Option<UploadEvent> {
    let (prefix, payload) = line.trim().split_once(' ')?;
    match prefix {
        PROGRESS_LINE => {
            let mut parts = payload.split_ascii_whitespace();
            let sent = parts.next()?.parse().ok()?;
            let total = parts.next()?.parse().ok()?;
            if parts.next().is_some() {
                return None;
            }
            Some(UploadEvent::Progress { sent, total })
        }
        DONE_LINE => serde_json::from_str::<DonePayload>(payload)
            .ok()
            .map(|payload| UploadEvent::Done {
                url: payload.url,
                heads_up: payload.heads_up.map(HeadsUpPayload::into_heads_up),
            }),
        FAILED_LINE => serde_json::from_str::<FailedPayload>(payload)
            .ok()
            .map(|payload| UploadEvent::Failed {
                error: payload.error,
                limit: payload.limit.map(LimitPayload::into_limit),
            }),
        _ => None,
    }
}

/// Run the hidden `upload-internal` command; `args` follows the command name.
pub fn run_command(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        return 2;
    };
    run(Path::new(path))
}

fn run(path: &Path) -> i32 {
    let config = crate::config::load_config().sanitized();
    let last_percent = std::cell::Cell::new(None::<u64>);
    let progress = |sent: u64, total: u64| {
        let percent = upload_percent(sent, total);
        if last_percent.get() == Some(percent) {
            return;
        }
        last_percent.set(Some(percent));
        write_line(&format!("{PROGRESS_LINE} {sent} {total}"));
    };

    match super::upload::upload_file_with_progress(&config, path, &progress) {
        Ok(result) => {
            // The account read is capped at two seconds. Carrying it in `done`
            // means the card has the near-limit cards before it starts its
            // success timer, so a slow endpoint cannot drop them.
            let heads_up = super::limit_prompt::usage_heads_up_without_cards(&config);
            let done = DonePayload {
                url: result.share_url,
                heads_up: heads_up.as_ref().map(HeadsUpPayload::from),
            };
            if write_payload(DONE_LINE, &done).is_err() {
                return 1;
            }
            0
        }
        Err(error) => {
            let limit = match &error {
                UploadError::UpgradeRequired(limit) => Some(LimitPayload::from(limit)),
                _ => None,
            };
            let failed = FailedPayload {
                error: error.to_string(),
                limit,
            };
            let _ = write_payload(FAILED_LINE, &failed);
            1
        }
    }
}

/// Integer percent, so the child reports each step once instead of on every
/// 64 KiB read. The card receives the byte counts themselves.
fn upload_percent(sent: u64, total: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    ((sent as u128 * 100) / total as u128).min(100) as u64
}

fn write_payload<T: Serialize>(prefix: &str, payload: &T) -> Result<(), ()> {
    let json = serde_json::to_string(payload).map_err(|_| ())?;
    write_line(&format!("{prefix} {json}"));
    Ok(())
}

fn write_line(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines_carry_the_real_byte_counts() {
        assert_eq!(
            parse_line("progress 512 2048\n"),
            Some(UploadEvent::Progress {
                sent: 512,
                total: 2048
            })
        );
    }

    #[test]
    fn a_done_line_carries_the_link() {
        let line = r#"done {"url":"https://cloud.example/s/abc"}"#;
        assert_eq!(
            parse_line(line),
            Some(UploadEvent::Done {
                url: "https://cloud.example/s/abc".to_string(),
                heads_up: None,
            })
        );
    }

    #[test]
    fn a_failed_line_keeps_the_structured_limit() {
        let line = concat!(
            r#"failed {"error":"No space left","limit":{"kind":"storage","#,
            r#""message":"No space left","used":2048,"max":2048,"#,
            r#""resets_at":null}}"#
        );
        assert_eq!(
            parse_line(line),
            Some(UploadEvent::Failed {
                error: "No space left".to_string(),
                limit: Some(CloudLimit {
                    kind: CloudLimitKind::Storage,
                    message: "No space left".to_string(),
                    used: Some(2048),
                    max: Some(2048),
                    resets_at: None,
                }),
            })
        );
    }

    #[test]
    fn a_done_line_carries_the_usage_heads_up() {
        let line = concat!(
            r#"done {"url":"https://cloud.example/s/abc","heads_up":{"#,
            r#""lines":["9 of 10 free uploads used this month."],"#,
            r#""cards":[{"kind":"monthly_uploads","message":"","used":9,"#,
            r#""max":10}]}}"#
        );
        let Some(UploadEvent::Done { url, heads_up }) = parse_line(line) else {
            panic!("a done line with a heads-up must parse");
        };
        assert_eq!(url, "https://cloud.example/s/abc");
        let heads_up = heads_up.expect("the usage heads-up");
        assert_eq!(
            heads_up.lines,
            vec!["9 of 10 free uploads used this month.".to_string()]
        );
        assert_eq!(heads_up.cards.len(), 1);
        assert_eq!(heads_up.cards[0].kind, CloudLimitKind::MonthlyUploads);
        assert_eq!(heads_up.cards[0].used, Some(9));
        assert_eq!(heads_up.cards[0].max, Some(10));
    }

    #[test]
    fn a_limit_payload_round_trips() {
        let limit = CloudLimit {
            kind: CloudLimitKind::MonthlyUploads,
            message: "Monthly uploads used".to_string(),
            used: Some(10),
            max: Some(10),
            resets_at: Some("2027-01-01T00:00:00Z".to_string()),
        };
        assert_eq!(LimitPayload::from(&limit).into_limit(), limit);
    }

    #[test]
    fn malformed_and_unknown_lines_are_ignored() {
        assert_eq!(parse_line(""), None);
        assert_eq!(
            parse_line("[cloud] Uploading /tmp/shot.png via XBackBone…"),
            None
        );
        assert_eq!(parse_line("progress 1"), None);
        assert_eq!(parse_line("progress 1 2 3"), None);
        assert_eq!(parse_line("done {"), None);
        assert_eq!(parse_line("done"), None);
        assert_eq!(
            parse_line(r#"done {"url":"https://cloud.example/s/abc"} extra"#),
            None
        );
    }

    #[test]
    fn upload_percent_maps_bytes_to_whole_percent() {
        assert_eq!(upload_percent(0, 0), 0);
        assert_eq!(upload_percent(0, 1000), 0);
        assert_eq!(upload_percent(500, 1000), 50);
        assert_eq!(upload_percent(1000, 1000), 100);
        assert_eq!(upload_percent(2000, 1000), 100);
    }

    #[test]
    fn the_child_runs_as_a_hidden_main_command() {
        let main = include_str!("../main.rs");
        assert!(main.contains("\"upload-internal\""));
        assert!(main.contains("upload_helper::run_command"));
    }

    #[test]
    fn the_child_never_copies_or_logs_the_link() {
        let source = include_str!("upload_helper.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production.contains("copy_text"),
            "the card owns the copy so a cancelled or stale result cannot overwrite the clipboard"
        );
        assert!(
            !production.contains("eprintln!"),
            "the child must not log anything that could name the link"
        );
    }
}
