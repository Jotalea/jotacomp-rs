// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c (session_run, event loop, DPMS check).
// Upstream copyright holders and the full derivation table are in NOTICE.

mod anim;
mod config;
mod events;
mod ffi;
mod paint;
mod perf;
mod region;
mod render;
mod rules;
mod session;
mod signals;
mod spike;
mod win;
mod x;

use session::{get_time_ms, get_time_us, DebugOpts, Session};
use x11rb::connection::Connection;

fn usage() -> ! {
    eprintln!(
        "usage: jotacomp [--trace-frames] [--no-effects] [--perf] [--fake-vsync-us N] [--spike]\n\
         The configuration is compiled in (see src/config.rs); the flags are debug aids only."
    );
    std::process::exit(2);
}

/// Ask for a scheduling priority above the clients we composite for. Under a CPU-heavy
/// game, an encoder and a browser, a normal-priority compositor misses frames even when its
/// own work is small. SCHED_RR needs CAP_SYS_NICE or an RLIMIT_RTPRIO (`limits.conf`); a
/// negative nice value needs CAP_SYS_NICE or RLIMIT_NICE. Both are tried; failure is only
/// logged. picom does the same.
fn raise_priority() {
    // SAFETY: plain libc calls on the calling process with valid arguments.
    unsafe {
        let param = libc::sched_param { sched_priority: 1 };
        if libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &param) == 0 {
            log::info!("scheduling: SCHED_RR priority 1");
            return;
        }
        let rt_err = std::io::Error::last_os_error();
        if libc::setpriority(libc::PRIO_PROCESS, 0, -10) == 0 {
            log::info!("scheduling: nice -10 (SCHED_RR refused: {rt_err})");
            return;
        }
        log::info!(
            "scheduling: normal (SCHED_RR refused: {rt_err}; nice refused: {}). \
             Grant RLIMIT_RTPRIO/RLIMIT_NICE in limits.conf or CAP_SYS_NICE to change that.",
            std::io::Error::last_os_error()
        );
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut opts = DebugOpts::default();
    let mut spike = false;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--fake-vsync-us" => opts.fake_vsync_us = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--test-device-reset" => opts.test_device_reset = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--trace-frames" => opts.trace_frames = true,
            "--no-effects" => opts.no_effects = true,
            "--perf" => opts.perf = true,
            "--spike" => spike = true,
            _ => usage(),
        }
    }
    if spike {
        if let Err(e) = spike::run() {
            eprintln!("spike failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    raise_priority();
    let mut s = match Session::new(opts) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("jotacomp: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = run(&mut s) {
        eprintln!("jotacomp: {e}");
        std::process::exit(1);
    }
}

/// `session_run` + the libev loop (`picom.c:2252-2256`, watchers at `picom.c:1996-2026`):
/// one `poll(2)` on the X fd; timers are the fade timer (one-shot), the animation timer
/// (timeout 0 while animating) and the 0.5 s DPMS check.
fn run(s: &mut Session) -> Result<(), String> {
    let fd = s.x.fd();
    let sig = signals::Signals::install()?;
    s.queue_redraw();
    let mut next_dpms = get_time_ms() + 500;
    loop {
        while let Ok(Some(ev)) = s.x.conn.poll_for_event() {
            s.ev_handle(ev);
        }
        // SIGINT/SIGTERM quit, SIGUSR1 rebuilds the backend (`picom.c:2003-2006`).
        let pending = sig.take();
        if pending.quit {
            log::info!("jotacomp is quitting...");
            s.quit = true;
        }
        if pending.reset {
            s.restart_backend("SIGUSR1");
        }
        if s.quit {
            break;
        }
        let now = get_time_ms();
        if let Some(t) = s.fade_timer {
            if now >= t {
                s.fade_timer = None;
                s.queue_redraw();
            }
        }
        if s.animation_timer_active {
            s.queue_redraw();
        }
        if now >= next_dpms {
            next_dpms = now + 500;
            s.check_dpms();
        }
        // Any state change that needs the server grab also needs a frame afterwards.
        if s.pending_updates {
            s.queue_redraw();
        }
        // One frame in flight at most (the C's `glFinish`): while the previous frame's GPU
        // work is still running, wait for it briefly and keep handling events instead of
        // blocking the whole loop on it.
        let mut gpu_busy = false;
        if s.redraw_needed {
            let t0 = get_time_us();
            gpu_busy = s.renderer.as_mut().map(|r| r.wait_previous_frame(1_000_000)).unwrap_or(false);
            s.perf.wait_us += get_time_us() - t0;
            if !gpu_busy {
                s.draw_callback()?;
                if s.quit {
                    break;
                }
            }
        }
        s.x.flush();
        match s.x.conn.poll_for_event() {
            Ok(Some(ev)) => {
                s.ev_handle(ev);
                continue;
            }
            Ok(None) => {}
            Err(e) => return Err(format!("X connection error: {e}")),
        }
        let now = get_time_ms();
        let mut timeout: i64 = if s.redraw_needed || gpu_busy {
            0
        } else if s.animation_timer_active {
            // Redirected, `present` paces the animation; unredirected nothing does, and the C
            // spins at 100 % CPU until it settles. Step it at ~60 Hz instead.
            if s.redirected { 0 } else { 16 }
        } else {
            next_dpms - now
        };
        if let Some(t) = s.fade_timer {
            timeout = timeout.min(t - now);
        }
        let timeout = timeout.clamp(0, 1000) as i32;
        let mut pfds = [
            libc::pollfd { fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: sig.read_fd, events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: both entries are valid pollfds we own; poll only reads/writes the array.
        let r = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout) };
        if r < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(format!("poll: {err}"));
            }
        }
    }
    s.unredirect_on_exit();
    Ok(())
}
