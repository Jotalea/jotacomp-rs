// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Original work. See NOTICE for the license status of original files.

//! Per-frame cost accounting, printed every `REPORT_EVERY` frames when `--perf` (or
//! `JOTACOMP_PERF=1`) is set. Everything is sampled on the main thread with
//! `CLOCK_MONOTONIC`; the GPU time comes from the renderer's timer query when available.

use crate::session::get_time_us;

const REPORT_EVERY: usize = 120;

#[derive(Default)]
pub struct Perf {
    pub enabled: bool,
    /// set at the start of `draw_callback`; `lap` measures from the previous lap
    t_lap: i64,
    updates_us: Vec<i64>,
    preprocess_us: Vec<i64>,
    submit_us: Vec<i64>,
    present_us: Vec<i64>,
    gpu_us: Vec<i64>,
    /// time spent in `wait_previous_frame` since the last report
    pub wait_us: i64,
    /// fraction of the screen painted / presented, in 1/1000
    paint_permille: Vec<i64>,
    present_permille: Vec<i64>,
    /// frames that went through `paint_all`
    frames: usize,
    /// `draw_callback` runs that painted nothing (no damage)
    pub skipped: usize,
    /// X round trips are not counted individually; `handle_pending_updates` grabs are
    pub grabs: usize,
    pub damage_fetches: usize,
    report_at: i64,
}

fn pct(v: &mut [i64], p: f64) -> i64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[((v.len() - 1) as f64 * p) as usize]
}

impl Perf {
    pub fn new(enabled: bool) -> Perf {
        Perf { enabled, report_at: get_time_us(), ..Default::default() }
    }
    #[inline]
    pub fn start(&mut self) {
        if self.enabled {
            self.t_lap = get_time_us();
        }
    }
    /// Time since the previous `start`/`lap`, in µs.
    #[inline]
    fn lap(&mut self) -> i64 {
        let now = get_time_us();
        let d = now - self.t_lap;
        self.t_lap = now;
        d
    }
    pub fn after_updates(&mut self) {
        if self.enabled {
            let d = self.lap();
            self.updates_us.push(d);
        }
    }
    pub fn after_preprocess(&mut self) {
        if self.enabled {
            let d = self.lap();
            self.preprocess_us.push(d);
        }
    }
    pub fn after_submit(&mut self, paint_area: i64, present_area: i64, screen_area: i64) {
        if self.enabled {
            let d = self.lap();
            self.submit_us.push(d);
            let pm = |a: i64| if screen_area > 0 { a * 1000 / screen_area } else { 0 };
            self.paint_permille.push(pm(paint_area));
            self.present_permille.push(pm(present_area));
        }
    }
    pub fn after_present(&mut self, gpu_ns: Option<u64>) {
        if !self.enabled {
            return;
        }
        let d = self.lap();
        self.present_us.push(d);
        if let Some(ns) = gpu_ns {
            self.gpu_us.push((ns / 1000) as i64);
        }
        self.frames += 1;
        if self.frames >= REPORT_EVERY {
            self.report();
        }
    }
    fn report(&mut self) {
        let now = get_time_us();
        let secs = (now - self.report_at) as f64 / 1e6;
        let fps = self.frames as f64 / secs.max(1e-6);
        log::info!(
            "perf: {:.1} fps over {:.1}s ({} frames, {} idle wakeups, {} grabs, {} damage fetches); \
             per frame µs p50/p99: updates {}/{} preprocess {}/{} submit {}/{} present {}/{} gpu {}/{}; \
             gpu wait {:.1} ms total; painted p50/p99 {:.1}%/{:.1}%, presented {:.1}%/{:.1}%",
            fps,
            secs,
            self.frames,
            self.skipped,
            self.grabs,
            self.damage_fetches,
            pct(&mut self.updates_us, 0.5),
            pct(&mut self.updates_us, 0.99),
            pct(&mut self.preprocess_us, 0.5),
            pct(&mut self.preprocess_us, 0.99),
            pct(&mut self.submit_us, 0.5),
            pct(&mut self.submit_us, 0.99),
            pct(&mut self.present_us, 0.5),
            pct(&mut self.present_us, 0.99),
            pct(&mut self.gpu_us, 0.5),
            pct(&mut self.gpu_us, 0.99),
            self.wait_us as f64 / 1000.0,
            pct(&mut self.paint_permille, 0.5) as f64 / 10.0,
            pct(&mut self.paint_permille, 0.99) as f64 / 10.0,
            pct(&mut self.present_permille, 0.5) as f64 / 10.0,
            pct(&mut self.present_permille, 0.99) as f64 / 10.0,
        );
        self.updates_us.clear();
        self.preprocess_us.clear();
        self.submit_us.clear();
        self.present_us.clear();
        self.gpu_us.clear();
        self.paint_permille.clear();
        self.present_permille.clear();
        self.wait_us = 0;
        self.frames = 0;
        self.skipped = 0;
        self.grabs = 0;
        self.damage_fetches = 0;
        self.report_at = now;
    }
}
