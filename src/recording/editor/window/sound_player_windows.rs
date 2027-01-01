// Windows preview sound: decodes the shared sound graph with ffmpeg and
// streams it into the default audio device through winmm's waveOut API.

use crate::recording::editor::sound::{SoundGraph, SoundPlan, CLICK_WAV};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

const SAMPLE_RATE: u32 = 48_000;
const BUFFER_FRAMES: usize = 2400;
const BLOCK_ALIGN: usize = 4;
const BUFFER_COUNT: usize = 6;
const POLL: std::time::Duration = std::time::Duration::from_millis(5);
const PREPARE_BYTES: usize = 48_000 / 2 * BLOCK_ALIGN;
const GO_POLL: std::time::Duration = std::time::Duration::from_millis(20);

type Go = Arc<(Mutex<Option<(Instant, f64)>>, Condvar)>;

static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether ffmpeg runs. Read once: the preview can ask on every frame, and
/// each probe starts a process.
pub(super) fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        crate::recording::editor::ffmpeg::ffmpeg_command()
            .arg("-version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

pub(super) struct SoundPlayer {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    go: Go,
}

impl SoundPlayer {
    /// Start playing `graph` now. Returns at once; decoding and output run on
    /// a thread.
    pub fn start(graph: SoundGraph) -> Option<Self> {
        let player = Self::launch(graph, 0);
        player.go(0.0);
        Some(player)
    }

    /// Let the thread start output. `late` is how many seconds of the stream
    /// the playhead has already run past the graph's position. Only the first
    /// call counts.
    pub fn go(&self, late: f64) {
        let (signal, wake) = &*self.go;
        let Ok(mut slot) = signal.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        *slot = Some((Instant::now(), late.max(0.0)));
        drop(slot);
        wake.notify_all();
    }

    /// Spawn the thread. `preread` is how many bytes it reads before it waits
    /// for the go signal.
    fn launch(graph: SoundGraph, preread: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let go: Go = Arc::new((Mutex::new(None), Condvar::new()));
        #[cfg(target_os = "windows")]
        {
            let thread_stop = stop.clone();
            let thread_child = child.clone();
            let thread_go = go.clone();
            std::thread::spawn(move || play(graph, preread, thread_go, thread_stop, thread_child));
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (graph, preread);
        }
        Self { stop, child, go }
    }
}

impl Drop for SoundPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Killing the child ends its stdout, which is what a blocked read
        // waits on; the thread waits for it on its own way out.
        if let Ok(mut slot) = self.child.lock() {
            if let Some(child) = slot.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// Write the graph to a script, start ffmpeg on it, and stream what it decodes.
#[cfg(target_os = "windows")]
fn play(
    graph: SoundGraph,
    preread: usize,
    go: Go,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<std::process::Child>>>,
) {
    let script = std::env::temp_dir().join(format!(
        "apexshot-preview-sound-{}-{}.txt",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    if std::fs::write(&script, graph.graph.as_bytes()).is_err() {
        return;
    }
    if let Some((mut child, mut stdout)) = spawn(&graph, &script) {
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
        } else if let Ok(mut slot) = child_slot.lock() {
            *slot = Some(child);
            drop(slot);
            output(&mut stdout, &go, preread, &stop);
        } else {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    if let Ok(mut slot) = child_slot.lock() {
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    let _ = std::fs::remove_file(&script);
}

/// ffmpeg decoding the script's graph into raw stereo samples on its stdout.
#[cfg(target_os = "windows")]
fn spawn(
    graph: &SoundGraph,
    script: &Path,
) -> Option<(std::process::Child, std::process::ChildStdout)> {
    use std::process::Stdio;
    let mut command = crate::recording::editor::ffmpeg::ffmpeg_command();
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    for input in &graph.inputs {
        if input.looped {
            command.args(["-stream_loop", "-1"]);
        }
        if input.seek > 0.0 {
            command.arg("-ss").arg(format!("{:.6}", input.seek));
        }
        command.arg("-i").arg(&input.path);
    }
    command
        .arg(graph_file_flag_for_this_ffmpeg())
        .arg(script)
        .args([
            "-map", "[a]", "-f", "s16le", "-ac", "2", "-ar", "48000", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    Some((child, stdout))
}

/// Open the default device and queue the stream into it until it ends or the
/// player is stopped.
#[cfg(target_os = "windows")]
fn output(stdout: &mut std::process::ChildStdout, go: &Go, preread: usize, stop: &AtomicBool) {
    use std::io::Read;
    let format = WaveFormatEx {
        format_tag: WAVE_FORMAT_PCM,
        channels: 2,
        samples_per_sec: SAMPLE_RATE,
        avg_bytes_per_sec: SAMPLE_RATE * BLOCK_ALIGN as u32,
        block_align: BLOCK_ALIGN as u16,
        bits_per_sample: 16,
        cb_size: 0,
    };
    let mut handle: *mut std::ffi::c_void = std::ptr::null_mut();
    if unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) } != 0 {
        return;
    }
    let mut buffers: Vec<Buffer> = (0..BUFFER_COUNT).map(|_| Buffer::new()).collect();
    let mut scratch = vec![0u8; BUFFER_FRAMES * BLOCK_ALIGN];
    let mut ended = false;
    // The stream is read ahead of the go signal, so a prepared player holds
    // its first half second by the time playback starts.
    let mut pending: Vec<u8> = Vec::new();
    while !ended && !stop.load(Ordering::SeqCst) {
        match stdout.read(&mut scratch) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(read) => {
                pending.extend_from_slice(&scratch[..read]);
                if pending.len() >= preread {
                    break;
                }
            }
            Err(ref error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                ended = true;
                break;
            }
        }
    }
    let mut started = None;
    if !ended {
        started = wait_for_go(go, stop);
        ended = started.is_none();
    }
    // The picture kept moving while ffmpeg started, so the stream has to skip
    // as much sound as the playhead has already run. Measured from the go
    // signal, so a prepared player skips only what the playhead ran past it.
    if let Some((instant, late)) = started {
        let mut skip = ((late + instant.elapsed().as_secs_f64()) * f64::from(SAMPLE_RATE)) as usize
            * BLOCK_ALIGN;
        let discard = skip.min(pending.len());
        pending.drain(..discard);
        skip -= discard;
        while skip > 0 && !stop.load(Ordering::SeqCst) {
            let want = skip.min(scratch.len());
            match stdout.read(&mut scratch[..want]) {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(read) => skip -= read,
                Err(ref error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }
    }
    let mut next = 0usize;
    while !ended && !stop.load(Ordering::SeqCst) {
        let buffer = &mut buffers[next];
        while buffer.written && !buffer.done() {
            if stop.load(Ordering::SeqCst) {
                ended = true;
                break;
            }
            std::thread::sleep(POLL);
        }
        if ended {
            break;
        }
        let mut filled = 0usize;
        // Bytes read ahead, and whatever the skip left of them, fill the
        // buffers before the stream is read again.
        if !pending.is_empty() {
            let take = pending.len().min(buffer.samples.len());
            buffer.samples[..take].copy_from_slice(&pending[..take]);
            pending.drain(..take);
            filled = take;
        }
        while filled < buffer.samples.len() {
            match stdout.read(&mut buffer.samples[filled..]) {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(read) => filled += read,
                Err(ref error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }
        // A device plays whole frames only, so a short final read is cut to
        // the last complete one.
        let filled = filled - filled % BLOCK_ALIGN;
        if filled == 0 {
            break;
        }
        buffer.length = filled as u32;
        if !buffer.queue(handle) {
            break;
        }
        next = (next + 1) % BUFFER_COUNT;
    }
    while !stop.load(Ordering::SeqCst)
        && buffers
            .iter()
            .any(|buffer| buffer.written && !buffer.done())
    {
        std::thread::sleep(POLL);
    }
    unsafe {
        waveOutReset(handle);
        for buffer in &mut buffers {
            if buffer.prepared {
                waveOutUnprepareHeader(handle, &mut *buffer.header, HEADER_SIZE);
            }
        }
        waveOutClose(handle);
    }
}

/// Wait for the go signal, checking for a stop while it does. None when the
/// player was stopped before it was told to go.
#[cfg(target_os = "windows")]
fn wait_for_go(go: &Go, stop: &AtomicBool) -> Option<(Instant, f64)> {
    let (signal, wake) = &**go;
    let mut slot = signal.lock().ok()?;
    while slot.is_none() {
        if stop.load(Ordering::SeqCst) {
            return None;
        }
        slot = wake.wait_timeout(slot, GO_POLL).ok()?.0;
    }
    slot.take()
}

/// The size of the header struct the device API takes.
#[cfg(target_os = "windows")]
const HEADER_SIZE: u32 = std::mem::size_of::<WaveHdr>() as u32;

/// One buffer and the header the device reads it through. The header is boxed
/// and the samples live on the heap, so neither address moves while the device
/// owns them.
#[cfg(target_os = "windows")]
struct Buffer {
    header: Box<WaveHdr>,
    samples: Vec<u8>,
    /// Bytes of `samples` the last read filled.
    length: u32,
    prepared: bool,
    written: bool,
}

#[cfg(target_os = "windows")]
impl Buffer {
    fn new() -> Self {
        let mut samples = vec![0u8; BUFFER_FRAMES * BLOCK_ALIGN];
        let header = Box::new(WaveHdr {
            data: samples.as_mut_ptr(),
            buffer_length: 0,
            bytes_recorded: 0,
            user: 0,
            flags: 0,
            loops: 0,
            next: std::ptr::null_mut(),
            reserved: 0,
        });
        Self {
            header,
            samples,
            length: 0,
            prepared: false,
            written: false,
        }
    }

    /// Whether the device has finished with the last write.
    fn done(&self) -> bool {
        // The driver writes the flag from its own thread while this waits.
        unsafe { std::ptr::read_volatile(std::ptr::addr_of!(self.header.flags)) & WHDR_DONE != 0 }
    }

    /// Hand `length` bytes to the device, preparing the header first.
    fn queue(&mut self, handle: *mut std::ffi::c_void) -> bool {
        unsafe {
            if self.prepared {
                waveOutUnprepareHeader(handle, &mut *self.header, HEADER_SIZE);
                self.prepared = false;
            }
            self.header.data = self.samples.as_mut_ptr();
            self.header.buffer_length = self.length;
            self.header.bytes_recorded = 0;
            std::ptr::write_volatile(std::ptr::addr_of_mut!(self.header.flags), 0);
            if waveOutPrepareHeader(handle, &mut *self.header, HEADER_SIZE) != 0 {
                return false;
            }
            self.prepared = true;
            if waveOutWrite(handle, &mut *self.header, HEADER_SIZE) != 0 {
                return false;
            }
        }
        self.written = true;
        true
    }
}

#[cfg(target_os = "windows")]
#[repr(C, packed(1))]
struct WaveFormatEx {
    format_tag: u16,
    channels: u16,
    samples_per_sec: u32,
    avg_bytes_per_sec: u32,
    block_align: u16,
    bits_per_sample: u16,
    cb_size: u16,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WaveHdr {
    data: *mut u8,
    buffer_length: u32,
    bytes_recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: *mut WaveHdr,
    reserved: usize,
}

#[cfg(target_os = "windows")]
const WAVE_MAPPER: u32 = u32::MAX;
#[cfg(target_os = "windows")]
const CALLBACK_NULL: u32 = 0;
#[cfg(target_os = "windows")]
const WHDR_DONE: u32 = 1;
#[cfg(target_os = "windows")]
const WAVE_FORMAT_PCM: u16 = 1;

#[cfg(target_os = "windows")]
#[link(name = "winmm")]
extern "system" {
    fn waveOutOpen(
        handle: *mut *mut std::ffi::c_void,
        device: u32,
        format: *const WaveFormatEx,
        callback: usize,
        instance: usize,
        flags: u32,
    ) -> u32;
    fn waveOutPrepareHeader(handle: *mut std::ffi::c_void, header: *mut WaveHdr, size: u32) -> u32;
    fn waveOutUnprepareHeader(
        handle: *mut std::ffi::c_void,
        header: *mut WaveHdr,
        size: u32,
    ) -> u32;
    fn waveOutWrite(handle: *mut std::ffi::c_void, header: *mut WaveHdr, size: u32) -> u32;
    fn waveOutReset(handle: *mut std::ffi::c_void) -> u32;
    fn waveOutClose(handle: *mut std::ffi::c_void) -> u32;
}

/// Whether the running player should be replaced: none is running, the sound
/// changed, or the playhead has left the position the sound predicts.

fn graph_file_flag_for_this_ffmpeg() -> &'static str {
    static FLAG: OnceLock<&'static str> = OnceLock::new();
    FLAG.get_or_init(|| {
        let help = crate::recording::editor::ffmpeg::ffmpeg_command()
            .args(["-hide_banner", "-h", "full"])
            .output()
            .map(|output| {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                text
            })
            .unwrap_or_default();
        if help.contains("-filter_complex_script") {
            "-filter_complex_script"
        } else {
            "-/filter_complex"
        }
    })
}
