//! A package upgrade and a logout ask window processes to close with SIGTERM.
//! Unhandled, it ends the process before the last change is written. The Rune
//! windows watch it here and close themselves.

#[cfg(target_os = "linux")]
mod signal {
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    static PIPE: AtomicI32 = AtomicI32::new(-1);
    static ASKED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: libc::c_int) {
        let byte = 1u8;
        // SAFETY: `write` is async-signal-safe and reads one valid byte.
        unsafe { libc::write(PIPE.load(Ordering::Relaxed), (&byte as *const u8).cast(), 1) };
    }

    /// Call `wake` whenever the process is asked to close.
    pub(crate) fn watch(wake: rune::Waker) {
        let mut ends = [0; 2];
        // SAFETY: `ends` holds the two descriptors `pipe2` writes.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return;
        }
        PIPE.store(ends[1], Ordering::Relaxed);
        std::thread::spawn(move || loop {
            let mut byte = 0u8;
            // SAFETY: reads at most one byte into `byte`.
            let read = unsafe { libc::read(ends[0], (&mut byte as *mut u8).cast(), 1) };
            if read == 1 {
                ASKED.store(true, Ordering::Release);
                wake();
            } else if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                break;
            }
        });
        let handler = on_signal as extern "C" fn(libc::c_int);
        // SAFETY: the handler only calls `write`.
        unsafe { libc::signal(libc::SIGTERM, handler as libc::sighandler_t) };
    }

    /// Whether a close was asked for since the last call.
    pub(crate) fn requested() -> bool {
        ASKED.swap(false, Ordering::AcqRel)
    }
}

#[cfg(target_os = "linux")]
pub(crate) use signal::{requested, watch};

/// Windows asks through the window's close request instead.
#[cfg(not(target_os = "linux"))]
pub(crate) fn watch(_: rune::Waker) {}

#[cfg(not(target_os = "linux"))]
pub(crate) fn requested() -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{sync::mpsc, sync::Arc, time::Duration};

    #[test]
    fn a_termination_request_wakes_the_editor_instead_of_ending_it() {
        let (send, woken) = mpsc::channel();
        watch(Arc::new(move || {
            let _ = send.send(());
        }));
        assert!(!requested());
        // SAFETY: the handler installed above takes the signal.
        unsafe { libc::raise(libc::SIGTERM) };
        woken.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(requested());
        assert!(!requested());
        // SAFETY: put the default back for the rest of the test run.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_DFL) };
    }
}
