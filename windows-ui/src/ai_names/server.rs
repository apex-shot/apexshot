//! The local llama.cpp server: one per user, started on demand.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::catalog::{ai_dir, model_path, model_spec, runtime_exe, ModelTier};

const HEALTH_POLL: Duration = Duration::from_millis(100);
const HEALTH_TIMEOUT: Duration = Duration::from_millis(250);

/// A record younger than this is a server still loading its model on a slow
/// PC, so it is left alone instead of being killed and started again.
const LOADING_GRACE: Duration = Duration::from_secs(120);

#[derive(Serialize, Deserialize)]
struct ServerInfo {
    pid: u32,
    port: u16,
    model: String,
}

pub struct Namer {
    pub base_url: String,
    pub deadline: Instant,
}

impl apexshot_organizer::ai::AiNamer for Namer {
    fn complete(&self, system: &str, examples: &[(&str, &str)], user: &str) -> Option<String> {
        complete(&self.base_url, system, examples, user, self.deadline)
    }
}

/// The base URL of a running server for `tier`, starting one when needed and
/// waiting until `deadline` for it to answer. None if it cannot be ready in time.
pub fn ensure_server(tier: ModelTier, deadline: Instant) -> Option<String> {
    let info = read_server();
    if let Some(info) = &info {
        let base = base_url(info.port);
        if info.model == model_spec(tier).file_name && healthy(&base, deadline) {
            return Some(base);
        }
    }
    if info.is_some() {
        stop_server();
    }

    let port = spawn_server(tier)?;
    let base = base_url(port);
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        if healthy(&base, deadline) {
            return Some(base);
        }
        let pause = deadline
            .saturating_duration_since(Instant::now())
            .min(HEALTH_POLL);
        if pause.is_zero() {
            return None;
        }
        std::thread::sleep(pause);
    }
}

/// What to do with the server recorded in server.json.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// The process is alive and answers; use it.
    Use,
    /// The process is gone or is not ours; start a new one.
    Spawn,
    /// The process is alive but still loading; leave it alone.
    Loading,
    /// The process is alive but silent for at least [`LOADING_GRACE`]: it may
    /// only be busy, so keep polling until the deadline and replace it then.
    Poll,
}

/// The decision for a recorded server: `alive` says the pid is our runtime,
/// `healthy` whether it answered, and `age` is how long ago the record was
/// written (None when that is unknown).
fn decide(alive: bool, healthy: bool, age: Option<Duration>) -> Decision {
    if !alive {
        return Decision::Spawn;
    }
    if healthy {
        return Decision::Use;
    }
    match age {
        Some(age) if age < LOADING_GRACE => Decision::Loading,
        _ => Decision::Poll,
    }
}

/// The base URL of a server already running for `tier`, or None when none is
/// up by `deadline`. Unlike [`ensure_server`], it never starts one.
///
/// A recorded process that is gone, or a server younger than [`LOADING_GRACE`]
/// that is not answering yet, returns None at once: waiting cannot make it
/// answer in time.
pub fn running_server(tier: ModelTier, deadline: Instant) -> Option<String> {
    // No record means nothing was started, so there is nothing to wait for.
    let info = read_server()?;
    if !same_model(&info.model, tier) {
        return None;
    }
    let base = base_url(info.port);
    let alive = is_our_server(info.pid);
    let answering = alive && healthy(&base, deadline);
    match decide(alive, answering, record_age()) {
        Decision::Use => Some(base),
        // A dead process, or a loading one, cannot answer in time.
        Decision::Spawn | Decision::Loading => None,
        Decision::Poll => loop {
            if Instant::now() >= deadline {
                return None;
            }
            if healthy(&base, deadline) {
                return Some(base);
            }
            let pause = deadline
                .saturating_duration_since(Instant::now())
                .min(HEALTH_POLL);
            if pause.is_zero() {
                return None;
            }
            std::thread::sleep(pause);
        },
    }
}

/// Start the model in the background when it is not already answering, so the
/// next capture finds it ready. It does not wait for the server to come up.
///
/// A live server younger than [`LOADING_GRACE`] is left to finish loading. A
/// dead process, a record for another model, or a server silent beyond that
/// grace is replaced.
pub fn start_server(tier: ModelTier) {
    if let Some(info) = read_server() {
        if !same_model(&info.model, tier) {
            stop_server();
        } else {
            let alive = is_our_server(info.pid);
            let answering = alive && healthy(&base_url(info.port), Instant::now() + HEALTH_TIMEOUT);
            match decide(alive, answering, record_age()) {
                Decision::Use | Decision::Loading => return,
                Decision::Spawn | Decision::Poll => stop_server(),
            }
        }
    }
    let _ = spawn_server(tier);
}

/// Start the server for `tier` and return its port, without waiting for it to
/// answer. None when the runtime, the model, or a free port is missing.
fn spawn_server(tier: ModelTier) -> Option<u16> {
    let exe = runtime_exe()?;
    let model = model_path(tier)?;
    let port = free_port()?;
    let threads = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(8);
    let port_arg = port.to_string();
    let threads_arg = threads.to_string();
    let mut command = Command::new(&exe);
    command
        .arg("-m")
        .arg(&model)
        .arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(&port_arg)
        .arg("-c")
        .arg("2048")
        // One request at a time: a single slot keeps the instructions cached
        // for every name instead of re-reading them in a cold slot.
        .arg("--parallel")
        .arg("1")
        .arg("-t")
        .arg(&threads_arg)
        .arg("--reasoning")
        .arg("off")
        .arg("--sleep-idle-seconds")
        .arg("300")
        .arg("--no-webui")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let child = command.spawn().ok()?;
    let pid = child.id();
    drop(child);

    write_server(&ServerInfo {
        pid,
        port,
        model: model_spec(tier).file_name.to_string(),
    });

    Some(port)
}

pub fn stop_server() {
    let Some(path) = server_path() else {
        return;
    };
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(info) = serde_json::from_str::<ServerInfo>(&raw) {
            // A reboot can leave a pid that now belongs to another program.
            if is_our_server(info.pid) {
                kill(info.pid);
            }
        }
    }
    let _ = fs::remove_file(path);
}

pub fn complete(
    base_url: &str,
    system: &str,
    examples: &[(&str, &str)],
    user: &str,
    deadline: Instant,
) -> Option<String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return None;
    }
    let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
    for (example_user, example_reply) in examples {
        messages.push(serde_json::json!({"role": "user", "content": example_user}));
        messages.push(serde_json::json!({"role": "assistant", "content": example_reply}));
    }
    messages.push(serde_json::json!({"role": "user", "content": user}));
    let body = serde_json::json!({
        "messages": messages,
        "max_tokens": 20,
        "temperature": 0.0,
        "chat_template_kwargs": {"enable_thinking": false},
    });
    let response = ureq::post(&format!("{base_url}/v1/chat/completions"))
        .timeout(left)
        .send_json(body)
        .ok()?;
    let reply: serde_json::Value = response.into_json().ok()?;
    reply
        .get("choices")?
        .get(0)?
        .get("message")?
        .get("content")?
        .as_str()
        .map(|content| content.to_string())
}

/// Time one naming request end to end (starting the server if needed), for the
/// speed check.
pub fn benchmark(tier: ModelTier) -> Option<Duration> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let base = ensure_server(tier, deadline)?;
    let started = Instant::now();
    complete(
        &base,
        apexshot_organizer::ai::SYSTEM_PROMPT,
        apexshot_organizer::ai::EXAMPLES,
        BENCHMARK_PROMPT,
        deadline,
    )?;
    Some(started.elapsed())
}

const BENCHMARK_PROMPT: &str = "App: Chrome\nWindow title: Home / X\nScreen text:\n\
Sam Lee @samlee\nOur new split keyboard ships next month\n\
Preorders open Friday for early testers";

fn healthy(base: &str, deadline: Instant) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    let timeout = left.min(HEALTH_TIMEOUT);
    match ureq::get(&format!("{base}/health")).timeout(timeout).call() {
        Ok(response) => response.status() == 200,
        Err(_) => false,
    }
}

fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    listener.local_addr().ok().map(|address| address.port())
}

fn server_path() -> Option<PathBuf> {
    ai_dir().map(|dir| dir.join("server.json"))
}

fn read_server() -> Option<ServerInfo> {
    let path = server_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// How long ago server.json was written. None when that cannot be read or the
/// time is in the future, which both mean the record is treated as old.
fn record_age() -> Option<Duration> {
    let path = server_path()?;
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    modified.elapsed().ok()
}

/// True when the record's model file is the one `tier` runs.
fn same_model(recorded: &str, tier: ModelTier) -> bool {
    recorded == model_spec(tier).file_name
}

fn write_server(info: &ServerInfo) {
    let Some(path) = server_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string(info) {
        let _ = fs::write(path, raw);
    }
}

#[cfg(target_os = "windows")]
fn kill(pid: u32) {
    use std::os::windows::process::CommandExt;

    let pid_arg = pid.to_string();
    let _ = Command::new("taskkill")
        .args(["/PID", pid_arg.as_str(), "/F"])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(target_os = "windows"))]
fn kill(_pid: u32) {}

/// True when `pid` is alive and its image is our runtime, so a stale pid from
/// before a reboot is not mistaken for the server.
#[cfg(target_os = "windows")]
fn is_our_server(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    if pid == 0 {
        return false;
    }
    let handle: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let ours = has_runtime_image(handle);
    let _ = unsafe { CloseHandle(handle) };
    ours
}

#[cfg(target_os = "windows")]
fn has_runtime_image(handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::STILL_ACTIVE;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, QueryFullProcessImageNameW};

    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 || code != STILL_ACTIVE as u32 {
        return false;
    }
    let Some(exe) = runtime_exe() else {
        return false;
    };
    let Some(expected) = exe.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) } == 0 {
        return false;
    }
    let len = (len as usize).min(buffer.len());
    let path = PathBuf::from(OsString::from_wide(&buffer[..len]));
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

#[cfg(not(target_os = "windows"))]
fn is_our_server(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_process_starts_a_new_server() {
        // A missing record never reaches `decide`; a dead process is the same
        // outcome: start one at once, with no waiting.
        assert_eq!(decide(false, false, Some(Duration::ZERO)), Decision::Spawn);
        assert_eq!(decide(false, true, Some(Duration::ZERO)), Decision::Spawn);
        assert_eq!(decide(false, false, None), Decision::Spawn);
    }

    #[test]
    fn an_answering_server_is_used() {
        assert_eq!(decide(true, true, Some(Duration::ZERO)), Decision::Use);
        assert_eq!(decide(true, true, None), Decision::Use);
    }

    #[test]
    fn a_young_silent_server_is_loading() {
        assert_eq!(decide(true, false, Some(Duration::ZERO)), Decision::Loading);
        assert_eq!(
            decide(true, false, Some(LOADING_GRACE - Duration::from_secs(1))),
            Decision::Loading
        );
    }

    #[test]
    fn the_loading_grace_ends_at_120_seconds() {
        assert_eq!(
            decide(true, false, Some(LOADING_GRACE - Duration::from_nanos(1))),
            Decision::Loading
        );
        assert_eq!(decide(true, false, Some(LOADING_GRACE)), Decision::Poll);
    }

    #[test]
    fn an_old_silent_server_is_polled_then_replaced() {
        assert_eq!(
            decide(true, false, Some(Duration::from_secs(3600))),
            Decision::Poll
        );
    }

    #[test]
    fn an_unknown_age_is_treated_as_old() {
        assert_eq!(decide(true, false, None), Decision::Poll);
    }

    #[test]
    fn a_record_for_another_model_does_not_match() {
        let standard = model_spec(ModelTier::Standard).file_name;
        assert!(same_model(standard, ModelTier::Standard));
        assert!(!same_model("some-other-model.gguf", ModelTier::Standard));
    }
}
