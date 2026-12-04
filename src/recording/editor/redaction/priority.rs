//! Keep a redaction scan from starving the rest of the machine.
//!
//! A scan is long, CPU-bound work: on a machine without a usable GPU every
//! model runs on the CPU, and the inference pools are sized to the cores. At
//! normal priority that work competes with the desktop, the user's other
//! applications and the editor's own window on equal terms, which on a small
//! laptop makes the whole system stutter. Every scan thread, inference worker
//! and decoder process therefore runs below normal priority: an idle machine
//! still gives the scan every core, and anything interactive preempts it.

use std::process::Command;

/// Lower the calling thread's scheduling priority. Call it only on threads
/// that exist for the scan, never on a UI thread.
pub(crate) fn lower_current_thread() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: the pseudo-handle names the calling thread and needs no
        // closing; a failure only leaves the priority unchanged.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
    #[cfg(target_os = "linux")]
    {
        // On Linux the nice value is per thread, and `who = 0` with
        // PRIO_PROCESS names the calling thread.
        // SAFETY: plain syscall with no pointers; a failure only leaves the
        // priority unchanged.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, BACKGROUND_NICE);
        }
    }
}

/// Lower every worker thread of an inference pool.
pub(crate) fn lower_pool(pool: &rten::ThreadPool) {
    pool.run(|| rayon::broadcast(|_| lower_current_thread()));
}

/// Start `command` below normal priority. On Windows this replaces the
/// command's creation flags, so it keeps the no-console flag the scan's
/// ffmpeg is created with.
pub(crate) fn background(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setpriority is async-signal-safe, touches no memory of the
        // parent, and its failure only leaves the child at normal priority.
        unsafe {
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, BACKGROUND_NICE);
                Ok(())
            });
        }
    }
    command
}

/// Nice value for scan work on Linux: clearly behind interactive work, not
/// so low that a busy desktop stalls the scan outright.
#[cfg(target_os = "linux")]
const BACKGROUND_NICE: libc::c_int = 10;
