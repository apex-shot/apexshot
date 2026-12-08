//! Segmented installer download with progress, verification, and cancellation.
//!
//! The installer is fetched over several ranged connections spread across the
//! mirror and GitHub; idle connections split the largest unfinished piece, so
//! the faster source carries more of the file. Near the end, an idle connection
//! takes over a piece whose connection is too slow to finish it soon. The
//! mirror is used only when GitHub's SHA256SUMS lists the installer and the
//! result is checked against it. Servers without range support fall back to one
//! stream.
//!
//! The worker is a plain thread because `ureq` blocks. The window drains its
//! events on the GTK main loop and never waits on the network itself.

use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use sha2::{Digest, Sha256};

use super::telemetry;

const USER_AGENT: &str = concat!("ApexShot/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const REPORT_INTERVAL: Duration = Duration::from_millis(100);
const BUFFER_SIZE: usize = 64 * 1024;
/// Tries per source before falling back or giving up; each retry resumes.
const ATTEMPTS_PER_SOURCE: u32 = 5;
/// The speed shown is an average over roughly this long, so it reads steadily.
const SPEED_WINDOW: Duration = Duration::from_secs(2);
/// Ranged connections a segmented download runs at once.
const MAX_CONNECTIONS: usize = 8;
/// A piece is only split when it still holds at least twice this much.
const MIN_SPLIT: u64 = 512 * 1024;
/// Connect and read budget for the range probe and the checksum list.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// A checksum list is a few hundred bytes; refuse anything larger.
const MAX_CHECKSUMS_BYTES: u64 = 64 * 1024;
/// Failed requests in a row on one source before it is dropped.
const SOURCE_FAILURE_LIMIT: u32 = 5;
/// A claim is given this long before its speed is judged.
const TAKEOVER_MIN_AGE: Duration = Duration::from_secs(2);
/// A piece is taken over only when it would otherwise need at least this long.
const TAKEOVER_ETA_SECS: f64 = 3.0;
/// A piece is only taken over by a connection at least this many times faster.
const TAKEOVER_SPEEDUP: f64 = 2.0;

/// One update to the download view.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `received` bytes of `total` are on disk. `total` stays `None` when the
    /// server does not send a length. `bytes_per_second` measures the window
    /// since the previous report.
    Progress {
        received: u64,
        total: Option<u64>,
        bytes_per_second: f64,
    },
    /// The complete installer is at this path.
    Finished(PathBuf),
    /// The user asked to stop; any partial file has been removed.
    Cancelled,
    /// The download could not finish. The message is safe to show.
    Failed(String),
}

/// Start downloading `url` into the app's update cache.
///
/// Returns the channel the caller drains and the path the installer will have
/// once it is complete.
pub fn start(
    url: &str,
    file_name: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(Receiver<Event>, PathBuf), String> {
    let directory = update_directory()
        .ok_or_else(|| "Could not find a local app-data folder for the update.".to_string())?;
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Could not create the update folder: {error}"))?;

    let destination = directory.join(sanitize_file_name(file_name));
    let partial = partial_path(&destination);
    let (sender, receiver) = async_channel::bounded(64);
    let url = url.to_string();
    let worker_destination = destination.clone();
    let telemetry = telemetry::Installer::new(&url, file_name);
    let asset_name = file_name.to_string();

    std::thread::spawn(move || {
        telemetry.started();
        // A stale partial from an earlier run is never trusted.
        let _ = fs::remove_file(&partial);

        let mut sources = Vec::new();
        if let Some(mirror) = mirror_url(&url) {
            sources.push(mirror);
        }
        sources.push(url.clone());
        let github = sources.len() - 1;

        let (expected, probes) = std::thread::scope(|scope| {
            let checksum = scope.spawn(|| expected_sha256(&url, &asset_name));
            let probes = probe_all(&sources);
            (checksum.join().ok().flatten(), probes)
        });
        let mut reachable: Vec<(usize, u64)> = probes
            .iter()
            .enumerate()
            .filter_map(|(index, outcome)| outcome.as_ref().ok().map(|total| (index, *total)))
            .collect();
        if expected.is_none() {
            reachable.retain(|(index, _)| *index == github);
        }
        if let Some((_, first)) = reachable.first().copied() {
            if reachable.iter().any(|(_, total)| *total != first) {
                reachable.retain(|(index, _)| *index == github);
            }
        }

        let mut progress = Progress::default();
        let mut result = Err(DownloadError::Failed(String::new()));
        if reachable.is_empty() {
            if let Some(mirror) = mirror_url(&url) {
                result = download_with_retries(&mirror, &partial, &cancel, &sender, &mut progress);
            }
            if matches!(result, Err(DownloadError::Failed(_))) {
                result = download_with_retries(&url, &partial, &cancel, &sender, &mut progress);
            }
            if result.is_ok() {
                if let Some(expected) = expected.as_deref() {
                    result = verify_sha256(&partial, expected);
                }
            }
        } else {
            let total = reachable[0].1;
            let mirror_took_part = reachable.iter().any(|(index, _)| *index != github);
            let github_total = reachable
                .iter()
                .find(|(index, _)| *index == github)
                .map(|(_, total)| *total);
            let segmented: Vec<String> = reachable
                .iter()
                .map(|(index, _)| sources[*index].clone())
                .collect();
            progress = Progress {
                received: total,
                total: Some(total),
                bytes_per_second: 0.0,
            };
            result = download_segmented(&segmented, total, &partial, &cancel, &sender);
            if result.is_ok() {
                if let Some(expected) = expected.as_deref() {
                    result = verify_sha256(&partial, expected);
                    if matches!(result, Err(DownloadError::Checksum)) && mirror_took_part {
                        if let Some(github_total) = github_total {
                            let _ = fs::remove_file(&partial);
                            progress = Progress {
                                received: github_total,
                                total: Some(github_total),
                                bytes_per_second: 0.0,
                            };
                            result = download_segmented(
                                std::slice::from_ref(&url),
                                github_total,
                                &partial,
                                &cancel,
                                &sender,
                            )
                            .and_then(|()| verify_sha256(&partial, expected));
                        }
                    }
                }
            }
        }
        if result.is_ok() {
            result = finish(&partial, &worker_destination, &progress);
        }
        match result {
            Ok(()) => {
                let size = fs::metadata(&worker_destination).map_or(0, |metadata| metadata.len());
                telemetry.completed(size);
                let _ = sender.send_blocking(Event::Finished(worker_destination));
            }
            Err(DownloadError::Cancelled) => {
                telemetry.failed("cancelled");
                let _ = fs::remove_file(&partial);
                let _ = sender.send_blocking(Event::Cancelled);
            }
            Err(DownloadError::Failed(message)) => {
                telemetry.failed("error");
                let _ = fs::remove_file(&partial);
                let _ = sender.send_blocking(Event::Failed(message));
            }
            Err(DownloadError::Checksum) => {
                telemetry.failed("checksum_mismatch");
                let _ = fs::remove_file(&partial);
                let _ = sender.send_blocking(Event::Failed(
                    "The download did not match the published checksum.".to_string(),
                ));
            }
        }
    });

    Ok((receiver, destination))
}

const GITHUB_RELEASE_DOWNLOADS: &str = "https://github.com/apex-shot/apexshot/releases/download/";
/// The measured download door holds the latest releases at the same
/// `<tag>/<name>` paths as GitHub's release downloads. It streams from the
/// Cloudflare mirror and counts the update, so Windows installs and updates
/// can be measured without any client-side telemetry.
const RELEASE_MIRROR: &str = "https://apexshot.org/dl/";

/// The mirror's copy of a GitHub release asset, if `url` is one.
fn mirror_url(url: &str) -> Option<String> {
    let path = url.strip_prefix(GITHUB_RELEASE_DOWNLOADS)?;
    (!path.is_empty()).then(|| format!("{RELEASE_MIRROR}{path}"))
}

/// The release's checksum list: the same directory as the asset, named
/// `SHA256SUMS`.
fn checksums_url(url: &str) -> Option<String> {
    let path = url.strip_prefix(GITHUB_RELEASE_DOWNLOADS)?;
    let (tag, asset) = path.split_once('/')?;
    if tag.is_empty() || asset.is_empty() {
        return None;
    }
    let directory = &url[..url.rfind('/')? + 1];
    Some(format!("{directory}SHA256SUMS"))
}

/// The published digest for the asset, when GitHub lists one. Best effort: any
/// trouble leaves the download unverified rather than stopped.
fn expected_sha256(url: &str, file_name: &str) -> Option<String> {
    let checksums = checksums_url(url)?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(PROBE_TIMEOUT)
        .timeout_read(PROBE_TIMEOUT)
        .user_agent(USER_AGENT)
        .build();
    let response = agent.get(&checksums).call().ok()?;
    let mut text = String::new();
    response
        .into_reader()
        .take(MAX_CHECKSUMS_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let raw = path.rsplit('/').next().unwrap_or_default();
    let asset = file_name_from_url(url);
    parse_sha256sums(&text)
        .into_iter()
        .find(|(name, _)| {
            name.as_str() == file_name || name.as_str() == raw || name.as_str() == asset.as_str()
        })
        .map(|(_, digest)| digest)
}

/// Parses `sha256sum` output into `(name, lowercase digest)` pairs, skipping
/// comments, blank lines, and anything that is not a digest and a name.
fn parse_sha256sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (digest, name) = line.split_once(char::is_whitespace)?;
            if digest.len() != 64 {
                return None;
            }
            if !digest
                .chars()
                .all(|character| character.is_ascii_hexdigit())
            {
                return None;
            }
            let name = name.trim();
            let name = name.strip_prefix('*').unwrap_or(name);
            (!name.is_empty()).then(|| (name.to_string(), digest.to_ascii_lowercase()))
        })
        .collect()
}

/// Asks a source for one byte so its size and range support are known.
fn probe(url: &str) -> Result<u64, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(PROBE_TIMEOUT)
        .timeout_read(PROBE_TIMEOUT)
        .user_agent(USER_AGENT)
        .build();
    let response = agent
        .get(url)
        .set("Range", "bytes=0-0")
        .call()
        .map_err(describe)?;
    if response.status() != 206 {
        return Err("The server did not serve the update in ranges.".to_string());
    }
    let Some(total) = content_range(response.header("Content-Range"))
        .filter(|(start, _end, _total)| *start == 0)
        .map(|(_start, _end, total)| total)
    else {
        return Err("The server did not serve the update in ranges.".to_string());
    };
    let mut reader = response.into_reader();
    let _ = io::copy(&mut reader, &mut io::sink());
    Ok(total)
}

/// Probes every source at once; the results line up with `urls`.
fn probe_all(urls: &[String]) -> Vec<Result<u64, String>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = urls
            .iter()
            .map(|url| scope.spawn(move || probe(url)))
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("The update source did not answer.".to_string()))
            })
            .collect()
    })
}

/// `%LOCALAPPDATA%\apexshot\updates` on Windows, the platform cache directory
/// elsewhere.
fn update_directory() -> Option<PathBuf> {
    dirs::cache_dir().map(|directory| directory.join("apexshot").join("updates"))
}

fn partial_path(destination: &Path) -> PathBuf {
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("update");
    destination.with_file_name(format!("{name}.part"))
}

enum DownloadError {
    Cancelled,
    Failed(String),
    /// The finished file did not match the published SHA-256.
    Checksum,
}

/// What a download has on disk so far, carried across retries and sources.
#[derive(Default)]
struct Progress {
    received: u64,
    total: Option<u64>,
    bytes_per_second: f64,
}

/// How one attempt ended.
enum Attempt {
    Cancelled,
    /// Worth trying again: the connection dropped, stalled, or the server hiccuped.
    Retry(String),
    /// Trying this source again will not help (missing file, disk error).
    Fatal(String),
}

fn download_with_retries(
    url: &str,
    partial: &Path,
    cancel: &AtomicBool,
    sender: &Sender<Event>,
    progress: &mut Progress,
) -> Result<(), DownloadError> {
    let mut last_error = String::new();
    for attempt in 0..ATTEMPTS_PER_SOURCE {
        if attempt > 0 && !wait_before_retry(attempt, cancel) {
            return Err(DownloadError::Cancelled);
        }
        match download_attempt(url, partial, cancel, sender, progress) {
            Ok(()) => return Ok(()),
            Err(Attempt::Cancelled) => return Err(DownloadError::Cancelled),
            Err(Attempt::Retry(message)) => last_error = message,
            Err(Attempt::Fatal(message)) => return Err(DownloadError::Failed(message)),
        }
    }
    Err(DownloadError::Failed(last_error))
}

/// Back off 1, 2, 4, 8 seconds, checking for a cancel every 100 ms. Returns
/// false when the user cancelled while waiting.
fn wait_before_retry(attempt: u32, cancel: &AtomicBool) -> bool {
    let wait = Duration::from_secs(1u64 << (attempt - 1).min(3));
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !cancel.load(Ordering::Relaxed)
}

/// 408, 429 and 5xx are passing server trouble; any other status is final for
/// this source.
fn is_retryable_status(code: u16) -> bool {
    code == 408 || code == 429 || code >= 500
}

/// The full size from a `Content-Range: bytes 100-199/200` header.
fn content_range_total(header: Option<&str>) -> Option<u64> {
    header?
        .rsplit('/')
        .next()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|total| *total > 0)
}

/// A `Content-Range: bytes START-END/TOTAL` header as `(start, end, total)`.
fn content_range(header: Option<&str>) -> Option<(u64, u64, u64)> {
    let header = header?.trim();
    let (unit, rest) = header.split_once(char::is_whitespace)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = rest.trim().split_once('/')?;
    let (start, end) = range.trim().split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = end.trim().parse::<u64>().ok()?;
    let total = total.trim().parse::<u64>().ok()?;
    if end < start || total == 0 || end >= total {
        return None;
    }
    Some((start, end, total))
}

/// An exponential average whose weight follows the time since the last
/// sample, so the shown speed settles over about `SPEED_WINDOW`.
fn smooth_rate(previous: f64, instant: f64, elapsed: Duration) -> f64 {
    if previous <= 0.0 {
        return instant;
    }
    let weight = 1.0 - (-elapsed.as_secs_f64() / SPEED_WINDOW.as_secs_f64()).exp();
    previous + (instant - previous) * weight
}

fn download_attempt(
    url: &str,
    partial: &Path,
    cancel: &AtomicBool,
    sender: &Sender<Event>,
    progress: &mut Progress,
) -> Result<(), Attempt> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Attempt::Cancelled);
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .user_agent(USER_AGENT)
        .build();

    let mut request = agent.get(url);
    if progress.received > 0 {
        request = request.set("Range", &format!("bytes={}-", progress.received));
    }
    let response = match request.call() {
        Ok(response) => response,
        // Everything was already on disk when the last attempt dropped.
        Err(ureq::Error::Status(416, _)) if progress.total == Some(progress.received) => {
            return Ok(());
        }
        Err(error @ ureq::Error::Status(code, _)) => {
            let message = describe(error);
            return Err(if is_retryable_status(code) {
                Attempt::Retry(message)
            } else {
                Attempt::Fatal(message)
            });
        }
        Err(error) => return Err(Attempt::Retry(describe(error))),
    };

    let resuming = progress.received > 0 && response.status() == 206;
    let total = if resuming {
        content_range_total(response.header("Content-Range"))
    } else {
        response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
    };
    if resuming && total.is_some() && progress.total.is_some() && total != progress.total {
        // A different file under the same name: start it from the beginning.
        progress.received = 0;
        progress.total = None;
        return Err(Attempt::Retry(
            "The download changed on the server.".to_string(),
        ));
    }
    if !resuming {
        // The server ignored the range or this is the first try.
        progress.received = 0;
    }
    if total.is_some() {
        progress.total = total;
    }

    let file = if resuming {
        OpenOptions::new().append(true).open(partial)
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(partial)
    }
    .map_err(|error| Attempt::Fatal(format!("Could not save the update: {error}")))?;
    let mut file = BufWriter::with_capacity(BUFFER_SIZE, file);
    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut last_report = Instant::now();
    let mut last_report_bytes = progress.received;

    // The first event carries the total as soon as the headers arrive, so the
    // card can show the file size before the first chunk lands.
    let _ = sender.try_send(Event::Progress {
        received: progress.received,
        total: progress.total,
        bytes_per_second: progress.bytes_per_second,
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Attempt::Cancelled);
        }
        let read = match reader.read(&mut buffer) {
            Ok(read) => read,
            Err(error) => {
                // Keep what arrived; the next attempt resumes from the bytes
                // actually on disk.
                drop(file);
                progress.received = fs::metadata(partial).map_or(0, |metadata| metadata.len());
                return Err(Attempt::Retry(format!("The download stopped: {error}")));
            }
        };
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|error| Attempt::Fatal(format!("Could not save the update: {error}")))?;
        progress.received += read as u64;

        let now = Instant::now();
        let elapsed = now.duration_since(last_report);
        if elapsed >= REPORT_INTERVAL {
            let instant =
                (progress.received - last_report_bytes) as f64 / elapsed.as_secs_f64().max(0.001);
            progress.bytes_per_second = smooth_rate(progress.bytes_per_second, instant, elapsed);
            last_report = now;
            last_report_bytes = progress.received;
            let _ = sender.try_send(Event::Progress {
                received: progress.received,
                total: progress.total,
                bytes_per_second: progress.bytes_per_second,
            });
        }
    }

    file.flush()
        .map_err(|error| Attempt::Fatal(format!("Could not save the update: {error}")))?;
    drop(file);

    if let Some(total) = progress.total {
        if progress.received < total {
            return Err(Attempt::Retry("The download ended early.".to_string()));
        }
    }
    Ok(())
}

/// Move the complete download into place once its size checks out.
fn finish(partial: &Path, destination: &Path, progress: &Progress) -> Result<(), DownloadError> {
    let size = fs::metadata(partial).map_or(0, |metadata| metadata.len());
    if size == 0 {
        return Err(DownloadError::Failed(
            "The server sent an empty download.".to_string(),
        ));
    }
    if progress.total.is_some_and(|total| total != size) {
        return Err(DownloadError::Failed(
            "The download is incomplete.".to_string(),
        ));
    }
    // `rename` replaces on Unix; Windows wants the destination gone first.
    let _ = fs::remove_file(destination);
    fs::rename(partial, destination)
        .map_err(|error| DownloadError::Failed(format!("Could not finish the update: {error}")))
}

/// One contiguous piece of the file, claimed by at most one connection.
struct Segment {
    position: u64,
    end: u64,
    busy: bool,
    claimed_at: Option<Instant>,
    claimed_from: u64,
}

/// The work still to fetch, split into pieces connections claim, steal, and
/// take over when an owner is too slow.
struct Plan {
    segments: Vec<Segment>,
}

impl Plan {
    /// Splits `[0, total)` into near-equal pieces, none shorter than
    /// `MIN_SPLIT` unless the file itself is smaller than that.
    fn new(total: u64, parts: usize) -> Plan {
        let parts = (total / MIN_SPLIT).min(parts.max(1) as u64).max(1) as usize;
        let piece = total / parts as u64;
        let mut segments = Vec::with_capacity(parts);
        let mut position = 0;
        for index in 0..parts {
            let end = if index + 1 == parts {
                total
            } else {
                position + piece
            };
            segments.push(Segment {
                position,
                end,
                busy: false,
                claimed_at: None,
                claimed_from: position,
            });
            position = end;
        }
        Plan { segments }
    }

    /// Claims an idle piece, or splits the largest busy one and claims its
    /// second half. A busy piece that would otherwise take too long is taken
    /// over whole by a connection at least twice as fast.
    fn take(&mut self, now: Instant, taker_rate: Option<f64>) -> Option<usize> {
        if let Some(index) = self
            .segments
            .iter()
            .position(|segment| !segment.busy && segment.position < segment.end)
        {
            let segment = &mut self.segments[index];
            let position = segment.position;
            segment.busy = true;
            segment.claimed_at = Some(now);
            segment.claimed_from = position;
            return Some(index);
        }
        let mut best: Option<(usize, u64)> = None;
        for (index, segment) in self.segments.iter().enumerate() {
            if !segment.busy {
                continue;
            }
            let remaining = segment.end - segment.position;
            if remaining < 2 * MIN_SPLIT {
                continue;
            }
            let better = match best {
                None => true,
                Some((_, length)) => remaining > length,
            };
            if better {
                best = Some((index, remaining));
            }
        }
        if let Some((index, remaining)) = best {
            let segment = &mut self.segments[index];
            let mid = segment.position + remaining / 2;
            let end = segment.end;
            segment.end = mid;
            self.segments.push(Segment {
                position: mid,
                end,
                busy: true,
                claimed_at: Some(now),
                claimed_from: mid,
            });
            return Some(self.segments.len() - 1);
        }

        let taker_rate = taker_rate?;
        let mut slowest: Option<(usize, f64)> = None;
        for (index, segment) in self.segments.iter().enumerate() {
            if !segment.busy {
                continue;
            }
            let remaining = segment.end - segment.position;
            if remaining == 0 {
                continue;
            }
            let Some(claimed_at) = segment.claimed_at else {
                continue;
            };
            let Some(age) = now.checked_duration_since(claimed_at) else {
                continue;
            };
            if age < TAKEOVER_MIN_AGE {
                continue;
            }
            let rate = (segment.position - segment.claimed_from) as f64 / age.as_secs_f64();
            if taker_rate < TAKEOVER_SPEEDUP * rate {
                continue;
            }
            let eta = remaining as f64 / rate.max(1.0);
            let slower = match slowest {
                None => true,
                Some((_, longest)) => eta > longest,
            };
            if slower {
                slowest = Some((index, eta));
            }
        }
        let (index, eta) = slowest?;
        if eta < TAKEOVER_ETA_SECS {
            return None;
        }
        let segment = &mut self.segments[index];
        let position = segment.position;
        let end = segment.end;
        segment.end = position;
        self.segments.push(Segment {
            position,
            end,
            busy: true,
            claimed_at: Some(now),
            claimed_from: position,
        });
        Some(self.segments.len() - 1)
    }

    /// Reserves the next bytes of a piece and returns where to write them and
    /// how many are still wanted.
    fn reserve(&mut self, index: usize, len: u64) -> (u64, u64) {
        let segment = &mut self.segments[index];
        let offset = segment.position;
        let allowed = len.min(segment.end - segment.position);
        segment.position += allowed;
        (offset, allowed)
    }

    fn release(&mut self, index: usize) {
        let segment = &mut self.segments[index];
        segment.busy = false;
        segment.claimed_at = None;
    }

    fn remaining(&self, index: usize) -> (u64, u64) {
        let segment = &self.segments[index];
        (segment.position, segment.end)
    }

    fn is_complete(&self) -> bool {
        self.segments
            .iter()
            .all(|segment| segment.position >= segment.end)
    }
}

/// One place the file can be fetched from, with its own connection pool.
struct Source {
    url: String,
    agent: ureq::Agent,
    failures: AtomicU32,
    dead: AtomicBool,
}

impl Source {
    fn new(url: String) -> Source {
        Source {
            url,
            agent: ureq::AgentBuilder::new()
                .timeout_connect(CONNECT_TIMEOUT)
                .timeout_read(READ_TIMEOUT)
                .user_agent(USER_AGENT)
                .build(),
            failures: AtomicU32::new(0),
            dead: AtomicBool::new(false),
        }
    }
}

/// The state the connection threads and the reporting loop share.
struct Shared {
    plan: Arc<Mutex<Plan>>,
    file: Arc<fs::File>,
    sources: Arc<Vec<Source>>,
    received: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    last_error: Arc<Mutex<String>>,
    total: u64,
}

fn lock_plan(plan: &Mutex<Plan>) -> std::sync::MutexGuard<'_, Plan> {
    plan.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn set_error(last_error: &Mutex<String>, message: String) {
    *last_error
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = message;
}

/// Records a failed request on `source`, retires a source that keeps failing,
/// and waits before the next try. Returns false when the user cancelled.
fn retry_later(
    source: &Source,
    last_error: &Mutex<String>,
    message: String,
    retryable: bool,
    cancel: &AtomicBool,
) -> bool {
    set_error(last_error, message);
    let attempt = if retryable {
        let failures = source.failures.fetch_add(1, Ordering::Relaxed) + 1;
        if failures >= SOURCE_FAILURE_LIMIT {
            source.dead.store(true, Ordering::Relaxed);
        }
        failures
    } else {
        source.dead.store(true, Ordering::Relaxed);
        1
    };
    wait_before_retry(attempt.clamp(1, 4), cancel)
}

/// Keeps the reporting loop's count of live connections accurate.
struct Running<'a>(&'a AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Downloads the whole file over `MAX_CONNECTIONS` ranged connections, letting
/// idle ones split and share the pieces still to fetch.
fn download_segmented(
    sources: &[String],
    total: u64,
    partial: &Path,
    cancel: &AtomicBool,
    sender: &Sender<Event>,
) -> Result<(), DownloadError> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(partial)
        .map_err(|error| DownloadError::Failed(format!("Could not save the update: {error}")))?;
    file.set_len(total)
        .map_err(|error| DownloadError::Failed(format!("Could not save the update: {error}")))?;
    let shared = Shared {
        plan: Arc::new(Mutex::new(Plan::new(total, MAX_CONNECTIONS))),
        file: Arc::new(file),
        sources: Arc::new(sources.iter().map(|url| Source::new(url.clone())).collect()),
        received: Arc::new(AtomicU64::new(0)),
        stop: Arc::new(AtomicBool::new(false)),
        last_error: Arc::new(Mutex::new(String::new())),
        total,
    };
    let running = Arc::new(AtomicUsize::new(MAX_CONNECTIONS));
    let mut progress = Progress {
        received: 0,
        total: Some(total),
        bytes_per_second: 0.0,
    };
    let mut last_report = Instant::now();
    let mut last_report_bytes = 0u64;
    let _ = sender.try_send(Event::Progress {
        received: 0,
        total: Some(total),
        bytes_per_second: 0.0,
    });

    let state = &shared;
    std::thread::scope(|scope| {
        for index in 0..MAX_CONNECTIONS {
            let running = Arc::clone(&running);
            scope.spawn(move || {
                let _running = Running(running.as_ref());
                connection_loop(index, state, cancel);
            });
        }
        while running.load(Ordering::Relaxed) > 0 {
            std::thread::sleep(REPORT_INTERVAL);
            let received = state.received.load(Ordering::Relaxed);
            let now = Instant::now();
            let elapsed = now.duration_since(last_report);
            let instant = (received - last_report_bytes) as f64 / elapsed.as_secs_f64().max(0.001);
            progress.bytes_per_second = smooth_rate(progress.bytes_per_second, instant, elapsed);
            progress.received = received;
            last_report = now;
            last_report_bytes = received;
            let _ = sender.try_send(Event::Progress {
                received,
                total: Some(total),
                bytes_per_second: progress.bytes_per_second,
            });
        }
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    if lock_plan(&shared.plan).is_complete() {
        return Ok(());
    }
    let message = shared
        .last_error
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    Err(DownloadError::Failed(if message.is_empty() {
        "The download stopped.".to_string()
    } else {
        message
    }))
}

fn connection_loop(index: usize, shared: &Shared, cancel: &AtomicBool) {
    let mut preferred = index % shared.sources.len();
    let mut last_rate: Option<f64> = None;
    loop {
        if cancel.load(Ordering::Relaxed) || shared.stop.load(Ordering::Relaxed) {
            return;
        }
        if shared.sources[preferred].dead.load(Ordering::Relaxed) {
            match shared
                .sources
                .iter()
                .position(|source| !source.dead.load(Ordering::Relaxed))
            {
                Some(live) => preferred = live,
                None => {
                    shared.stop.store(true, Ordering::Relaxed);
                    let mut error = shared
                        .last_error
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    if error.is_empty() {
                        *error = "The download stopped.".to_string();
                    }
                    return;
                }
            }
        }
        let source = &shared.sources[preferred];

        let segment = lock_plan(&shared.plan).take(Instant::now(), last_rate);
        let Some(segment) = segment else {
            return;
        };

        let (position, end) = lock_plan(&shared.plan).remaining(segment);
        if position >= end {
            lock_plan(&shared.plan).release(segment);
            continue;
        }

        let request_started = Instant::now();
        let response = source
            .agent
            .get(&source.url)
            .set("Range", &format!("bytes={position}-{}", end - 1))
            .call();
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                lock_plan(&shared.plan).release(segment);
                let retryable = match &error {
                    ureq::Error::Status(code, _) => is_retryable_status(*code),
                    _ => true,
                };
                if !retry_later(
                    source,
                    &shared.last_error,
                    describe(error),
                    retryable,
                    cancel,
                ) {
                    return;
                }
                continue;
            }
        };

        let served = response.status() == 206
            && content_range(response.header("Content-Range")).is_some_and(
                |(start, _end, range_total)| start == position && range_total == shared.total,
            );
        if !served {
            lock_plan(&shared.plan).release(segment);
            let message = "The server did not serve the update in ranges.".to_string();
            if !retry_later(source, &shared.last_error, message, false, cancel) {
                return;
            }
            continue;
        }

        let mut reader = response.into_reader();
        let mut buffer = vec![0u8; BUFFER_SIZE];
        let mut failure = None;
        let mut written = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) || shared.stop.load(Ordering::Relaxed) {
                lock_plan(&shared.plan).release(segment);
                return;
            }
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) => {
                    failure = Some(format!("The download stopped: {error}"));
                    break;
                }
            };
            let (offset, allowed) = lock_plan(&shared.plan).reserve(segment, read as u64);
            if allowed == 0 {
                break;
            }
            if let Err(error) = write_all_at(&shared.file, &buffer[..allowed as usize], offset) {
                lock_plan(&shared.plan).release(segment);
                shared.stop.store(true, Ordering::Relaxed);
                set_error(
                    &shared.last_error,
                    format!("Could not save the update: {error}"),
                );
                return;
            }
            shared.received.fetch_add(allowed, Ordering::Relaxed);
            source.failures.store(0, Ordering::Relaxed);
            written += allowed;
            if allowed < read as u64 {
                break;
            }
        }
        drop(reader);
        if written >= 64 * 1024 {
            let elapsed = request_started.elapsed().as_secs_f64();
            last_rate = Some(written as f64 / elapsed.max(0.001));
        }

        let (position, end) = lock_plan(&shared.plan).remaining(segment);
        lock_plan(&shared.plan).release(segment);
        if failure.is_none() && position < end {
            failure = Some("The download ended early.".to_string());
        }
        if let Some(message) = failure {
            if !retry_later(source, &shared.last_error, message, true, cancel) {
                return;
            }
        }
    }
}

/// Writes at an offset without moving the shared file cursor.
#[cfg(windows)]
fn write_all_at(file: &fs::File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut remaining = buf;
    let mut offset = offset;
    while !remaining.is_empty() {
        match file.seek_write(remaining, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "could not write the whole buffer",
                ))
            }
            Ok(written) => {
                remaining = &remaining[written..];
                offset += written as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(file: &fs::File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(buf, offset)
}

/// Lowercase hex SHA-256 of a file, read in 1 MiB chunks.
fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Confirms the file on disk matches the published digest.
fn verify_sha256(partial: &Path, expected: &str) -> Result<(), DownloadError> {
    match sha256_file(partial) {
        Ok(actual) if actual == expected => Ok(()),
        Ok(_) => Err(DownloadError::Checksum),
        Err(error) => Err(DownloadError::Failed(format!(
            "Could not check the update: {error}"
        ))),
    }
}

/// `ureq`'s error text already names the stage; keep it on one line and free
/// of the request URL's query string for the window's error label.
fn describe(error: ureq::Error) -> String {
    let text = error.to_string();
    let text = text.replace('\n', " ");
    if let Some((head, _)) = text.split_once(": https://") {
        format!("{head}.")
    } else {
        text
    }
}

/// The asset name at the end of a URL, with any query or fragment removed and
/// Windows' reserved characters replaced.
pub fn file_name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or_default();
    sanitize_file_name(name)
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        "ApexShot-update-setup.exe".to_string()
    } else {
        cleaned
    }
}

/// Decimal units, matching the release API's byte counts and the installer's
/// own size display.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// A transfer rate in the same units as the file sizes.
pub fn format_rate(bytes_per_second: f64) -> String {
    format!(
        "{}/s",
        format_bytes(bytes_per_second.max(0.0).round() as u64)
    )
}

/// `16.8%` once the total is known, or the bytes received when it is not.
pub fn progress_text(received: u64, total: Option<u64>) -> String {
    match total.filter(|total| *total > 0) {
        Some(total) => format!(
            "{:.1}%",
            (received as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
        ),
        None => format_bytes(received),
    }
}

/// `24.36 MB / 175.39 MB`, or the received size when the server sends none.
pub fn size_text(received: u64, total: Option<u64>) -> String {
    match total.filter(|total| *total > 0) {
        Some(total) => format!("{} / {}", format_bytes(received), format_bytes(total)),
        None => format_bytes(received),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_assets_are_fetched_from_the_mirror_first() {
        assert_eq!(
            mirror_url(
                "https://github.com/apex-shot/apexshot/releases/download/v0.3.1/ApexShot-0.3.1-setup.exe"
            )
            .as_deref(),
            Some("https://apexshot.org/dl/v0.3.1/ApexShot-0.3.1-setup.exe")
        );
        assert_eq!(
            mirror_url("https://example.test/ApexShot-0.3.1-setup.exe"),
            None
        );
        assert_eq!(
            mirror_url("https://github.com/apex-shot/apexshot/releases/download/"),
            None
        );
    }

    #[test]
    fn sizes_use_decimal_units_and_two_decimals() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_000), "1.00 KB");
        assert_eq!(format_bytes(24_360_000), "24.36 MB");
        assert_eq!(format_bytes(1_500_000_000), "1.50 GB");
    }

    #[test]
    fn rates_and_progress_match_the_size_units() {
        assert_eq!(format_rate(2_990_000.0), "2.99 MB/s");
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(progress_text(1_680, Some(10_000)), "16.8%");
        assert_eq!(progress_text(500, None), "500 B");
        assert_eq!(progress_text(10_000, Some(10_000)), "100.0%");
        assert_eq!(
            size_text(24_360_000, Some(145_390_000)),
            "24.36 MB / 145.39 MB"
        );
        assert_eq!(size_text(512, None), "512 B");
    }

    #[test]
    fn asset_names_come_from_the_url_path() {
        assert_eq!(
            file_name_from_url("https://github.test/ApexShot-0.2.37-setup.exe"),
            "ApexShot-0.2.37-setup.exe"
        );
        assert_eq!(
            file_name_from_url("https://github.test/a/ApexShot-0.2.37-setup.exe?token=1#notes"),
            "ApexShot-0.2.37-setup.exe"
        );
        assert_eq!(
            file_name_from_url("https://github.test/release/"),
            "ApexShot-update-setup.exe"
        );
        assert_eq!(
            file_name_from_url("https://github.test/a/.."),
            "ApexShot-update-setup.exe"
        );
    }

    #[test]
    fn asset_names_drop_characters_windows_reserves() {
        assert_eq!(
            file_name_from_url("https://github.test/a/ApexShot:0.2.37*.exe"),
            "ApexShot_0.2.37_.exe"
        );
    }

    #[test]
    fn the_partial_file_sits_beside_the_final_name() {
        let destination = Path::new(r"C:\Updates\ApexShot-0.2.37-setup.exe");
        assert_eq!(
            partial_path(destination),
            Path::new(r"C:\Updates\ApexShot-0.2.37-setup.exe.part")
        );
    }

    #[test]
    fn content_range_gives_the_full_size() {
        assert_eq!(content_range_total(Some("bytes 100-199/200")), Some(200));
        assert_eq!(
            content_range_total(Some("bytes 0-0/181576975")),
            Some(181_576_975)
        );
        assert_eq!(content_range_total(Some("bytes 100-199/*")), None);
        assert_eq!(content_range_total(None), None);
    }

    #[test]
    fn passing_server_trouble_is_retried_and_a_missing_file_is_not() {
        assert!(is_retryable_status(503));
        assert!(is_retryable_status(429));
        assert!(is_retryable_status(408));
        assert!(!is_retryable_status(404));
        assert!(!is_retryable_status(403));
    }

    #[test]
    fn the_shown_speed_settles_instead_of_jumping() {
        let tick = Duration::from_millis(100);
        assert_eq!(smooth_rate(0.0, 2_000_000.0, tick), 2_000_000.0);
        // One 100 ms dip to zero barely moves a steady 2 MB/s reading.
        let dipped = smooth_rate(2_000_000.0, 0.0, tick);
        assert!(dipped > 1_850_000.0 && dipped < 2_000_000.0);
        // A sustained change is followed within a few seconds.
        let mut rate = 2_000_000.0;
        for _ in 0..60 {
            rate = smooth_rate(rate, 1_000_000.0, tick);
        }
        assert!((rate - 1_000_000.0).abs() < 60_000.0);
    }

    #[test]
    fn content_ranges_describe_the_served_bytes() {
        assert_eq!(
            content_range(Some("bytes 0-0/248741544")),
            Some((0, 0, 248_741_544))
        );
        assert_eq!(
            content_range(Some("bytes 100-199/200")),
            Some((100, 199, 200))
        );
        assert_eq!(content_range(Some("bytes 5-4/10")), None);
        assert_eq!(content_range(Some("bytes 0-10/10")), None);
        assert_eq!(content_range(Some("items 0-1/2")), None);
        assert_eq!(content_range(None), None);
    }

    #[test]
    fn checksum_lines_are_read_leniently() {
        let lower = "ab".repeat(32);
        let upper = "CD".repeat(32);
        let text = format!(
            "# SHA256SUMS\n\n{lower}  ApexShot-0.4.1-setup.exe\n{upper} *ApexShot-0.4.1-setup.sha256\nnot-a-digest  other.exe\n{lower}\n"
        );
        assert_eq!(
            parse_sha256sums(&text),
            vec![
                ("ApexShot-0.4.1-setup.exe".to_string(), lower),
                ("ApexShot-0.4.1-setup.sha256".to_string(), "cd".repeat(32)),
            ]
        );
    }

    #[test]
    fn checksums_live_beside_the_release_asset() {
        assert_eq!(
            checksums_url(
                "https://github.com/apex-shot/apexshot/releases/download/v0.4.1/ApexShot-0.4.1-setup.exe"
            )
            .as_deref(),
            Some("https://github.com/apex-shot/apexshot/releases/download/v0.4.1/SHA256SUMS")
        );
        assert_eq!(checksums_url("https://example.test/a.exe"), None);
    }

    #[test]
    fn a_plan_covers_the_file_in_contiguous_pieces() {
        let total = 10 * MIN_SPLIT;
        let plan = Plan::new(total, 8);
        assert_eq!(plan.segments.len(), 8);
        assert_eq!(plan.segments[0].position, 0);
        assert_eq!(plan.segments.last().unwrap().end, total);
        for pair in plan.segments.windows(2) {
            assert_eq!(pair[0].end, pair[1].position);
            assert!(pair[0].end > pair[0].position);
        }
        assert!(plan.segments.iter().all(|segment| !segment.busy));

        let small = Plan::new(MIN_SPLIT / 2, 8);
        assert_eq!(small.segments.len(), 1);
        assert_eq!(small.segments[0].position, 0);
        assert_eq!(small.segments[0].end, MIN_SPLIT / 2);
    }

    #[test]
    fn take_prefers_idle_pieces_and_splits_the_largest_busy_one() {
        let mut plan = Plan::new(4 * MIN_SPLIT, 2);
        let now = Instant::now();
        assert_eq!(plan.segments.len(), 2);
        assert_eq!(plan.take(now, None), Some(0));
        assert_eq!(plan.take(now, None), Some(1));

        let stolen = plan.take(now, None).expect("the largest piece splits");
        assert_eq!(stolen, 2);
        assert_eq!(plan.remaining(0), (0, MIN_SPLIT));
        assert_eq!(plan.remaining(stolen), (MIN_SPLIT, 2 * MIN_SPLIT));

        let second = plan.take(now, None).expect("the other piece splits too");
        assert_eq!(second, 3);
        assert_eq!(plan.remaining(1), (2 * MIN_SPLIT, 3 * MIN_SPLIT));
        assert_eq!(plan.remaining(second), (3 * MIN_SPLIT, 4 * MIN_SPLIT));
        assert_eq!(plan.take(now, None), None);
    }

    #[test]
    fn reserving_after_a_steal_stops_at_the_new_end() {
        let mut plan = Plan::new(4 * MIN_SPLIT, 1);
        let now = Instant::now();
        assert_eq!(plan.take(now, None), Some(0));
        let stolen = plan.take(now, None).expect("the only piece splits");
        assert_eq!(stolen, 1);

        assert_eq!(plan.reserve(0, 3 * MIN_SPLIT), (0, 2 * MIN_SPLIT));
        assert_eq!(plan.remaining(0), (2 * MIN_SPLIT, 2 * MIN_SPLIT));
        assert_eq!(plan.reserve(0, MIN_SPLIT), (2 * MIN_SPLIT, 0));
        plan.release(0);
        assert!(!plan.segments[0].busy);
    }

    #[test]
    fn a_slow_piece_is_taken_over_near_the_end() {
        let mut plan = Plan::new(MIN_SPLIT, 1);
        let start = Instant::now();
        assert_eq!(plan.take(start, None), Some(0));
        assert_eq!(plan.reserve(0, 1024), (0, 1024));
        assert_eq!(
            plan.take(start + Duration::from_secs(1), Some(1_000_000.0)),
            None
        );
        assert_eq!(
            plan.take(start + Duration::from_secs(4), Some(1_000_000.0)),
            Some(1)
        );
        assert_eq!(plan.remaining(1), (1024, MIN_SPLIT));
        assert_eq!(plan.remaining(0), (1024, 1024));
        assert_eq!(plan.reserve(0, 10), (1024, 0));
    }

    #[test]
    fn a_fast_piece_is_left_alone() {
        let mut plan = Plan::new(MIN_SPLIT, 1);
        let start = Instant::now();
        assert_eq!(plan.take(start, None), Some(0));
        assert_eq!(plan.reserve(0, MIN_SPLIT - 1000), (0, MIN_SPLIT - 1000));
        assert_eq!(
            plan.take(start + Duration::from_secs(4), Some(1_000_000.0)),
            None
        );
    }

    #[test]
    fn a_slower_connection_does_not_take_over() {
        let mut plan = Plan::new(MIN_SPLIT, 1);
        let start = Instant::now();
        assert_eq!(plan.take(start, None), Some(0));
        assert_eq!(plan.reserve(0, 1024), (0, 1024));
        assert_eq!(plan.take(start + Duration::from_secs(4), Some(300.0)), None);
        assert_eq!(plan.take(start + Duration::from_secs(4), None), None);
        assert_eq!(
            plan.take(start + Duration::from_secs(4), Some(1_000.0)),
            Some(1)
        );
    }

    struct TestServer {
        address: std::net::SocketAddr,
    }

    impl TestServer {
        fn start(data: Vec<u8>, missing: bool) -> TestServer {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let data = data.clone();
                    std::thread::spawn(move || serve(stream, &data, missing));
                }
            });
            TestServer { address }
        }

        fn url(&self) -> String {
            format!("http://{}/update.exe", self.address)
        }
    }

    fn serve(mut stream: std::net::TcpStream, data: &[u8], missing: bool) {
        use std::io::{BufRead, BufReader, Write};

        let Ok(clone) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(clone);
        let mut request = String::new();
        if reader.read_line(&mut request).is_err() {
            return;
        }
        let mut range = None;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("range") {
                    range = parse_test_range(value.trim());
                }
            }
        }
        if missing {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
        match range {
            Some((start, end)) => {
                if start >= data.len() as u64 {
                    let _ = stream.write_all(
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                }
                let start = start as usize;
                let end = (end as usize).min(data.len() - 1);
                let body = &data[start..=end];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len(),
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
            None => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(data);
            }
        }
    }

    fn parse_test_range(value: &str) -> Option<(u64, u64)> {
        let value = value.trim();
        let value = value.strip_prefix("bytes=")?;
        let (start, end) = value.split_once('-')?;
        let start = start.trim().parse().ok()?;
        let end = end.trim();
        let end = if end.is_empty() {
            u64::MAX
        } else {
            end.parse().ok()?
        };
        Some((start, end))
    }

    fn test_payload(length: usize) -> Vec<u8> {
        let mut state = 0x1234_5678_9abc_def0u64;
        (0..length)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) as u8
            })
            .collect()
    }

    fn test_download_path(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "apexshot-download-test-{label}-{}-{stamp}.part",
            std::process::id()
        ))
    }

    #[test]
    fn ranged_connections_share_a_download_between_sources() {
        let data = test_payload(5 * MIN_SPLIT as usize + 12_345);
        let first = TestServer::start(data.clone(), false);
        let second = TestServer::start(data.clone(), false);
        let path = test_download_path("two-sources");
        let cancel = AtomicBool::new(false);
        let (sender, _receiver) = async_channel::bounded(1024);

        let result = download_segmented(
            &[first.url(), second.url()],
            data.len() as u64,
            &path,
            &cancel,
            &sender,
        );

        assert!(result.is_ok());
        assert!(fs::read(&path).unwrap() == data);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_failing_source_hands_its_pieces_to_the_other() {
        let data = test_payload(5 * MIN_SPLIT as usize + 12_345);
        let missing = TestServer::start(Vec::new(), true);
        let working = TestServer::start(data.clone(), false);
        let path = test_download_path("one-missing");
        let cancel = AtomicBool::new(false);
        let (sender, _receiver) = async_channel::bounded(1024);

        let result = download_segmented(
            &[missing.url(), working.url()],
            data.len() as u64,
            &path,
            &cancel,
            &sender,
        );

        assert!(result.is_ok());
        assert!(fs::read(&path).unwrap() == data);
        let _ = fs::remove_file(&path);
    }
}
