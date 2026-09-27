// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c (reset_enable / exit_enable, SIGUSR1 and SIGINT).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! Signal handling through a self-pipe, so that a signal wakes the `poll(2)` in the main
//! loop instead of being noticed only at the next X event.
//!
//! picom installs libev signal watchers (`picom.c:2003-2006`): SIGUSR1 resets the
//! compositor, SIGINT quits. libev implements those with a self-pipe as well.
//!
//! SIGTERM is a deliberate addition (NOTES.md §3): the C has no handler for it, so
//! `pkill picom` or a systemd stop kills it by the default disposition and leaves the
//! screen redirected until the X server notices the connection drop.

use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

static WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static GOT_QUIT: AtomicBool = AtomicBool::new(false);
static GOT_RESET: AtomicBool = AtomicBool::new(false);

/// The signal handler. Everything it does must be async-signal-safe: two atomic stores and
/// a one-byte `write(2)` to a non-blocking pipe whose write end is never closed. No
/// allocation, no locks, no logging.
extern "C" fn handler(sig: libc::c_int) {
    if sig == libc::SIGUSR1 {
        GOT_RESET.store(true, Ordering::SeqCst);
    } else {
        GOT_QUIT.store(true, Ordering::SeqCst);
    }
    let fd = WRITE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte = [b'!'];
        // SAFETY: `fd` is the write end of our own pipe, opened non-blocking and never
        // closed; a short write or EAGAIN is fine because the flags above carry the state.
        unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
    }
}

pub struct Signals {
    /// Poll this alongside the X connection; readable means a signal arrived.
    pub read_fd: RawFd,
}

#[derive(Default, Clone, Copy)]
pub struct Pending {
    pub quit: bool,
    pub reset: bool,
}

impl Signals {
    pub fn install() -> Result<Signals, String> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` is a valid two-element array for pipe2 to fill in.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return Err(format!("pipe2: {}", std::io::Error::last_os_error()));
        }
        WRITE_FD.store(fds[1], Ordering::SeqCst);
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGUSR1] {
            // SAFETY: a zeroed sigaction filled in below; `handler` is async-signal-safe and
            // has the right ABI. SA_RESTART is deliberately NOT set, so `poll` returns EINTR
            // and the loop re-checks the flags even if the pipe byte is lost.
            unsafe {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = handler as *const () as usize;
                libc::sigemptyset(&mut sa.sa_mask);
                sa.sa_flags = 0;
                if libc::sigaction(sig, &sa, std::ptr::null_mut()) != 0 {
                    return Err(format!("sigaction({sig}): {}", std::io::Error::last_os_error()));
                }
            }
        }
        Ok(Signals { read_fd: fds[0] })
    }

    /// Drain the pipe and report (and clear) what arrived.
    pub fn take(&self) -> Pending {
        let mut buf = [0u8; 64];
        // SAFETY: reading into a local buffer from our own non-blocking pipe; it returns
        // -1/EAGAIN when empty, which ends the loop.
        while unsafe { libc::read(self.read_fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
        Pending {
            quit: GOT_QUIT.swap(false, Ordering::SeqCst),
            reset: GOT_RESET.swap(false, Ordering::SeqCst),
        }
    }
}
