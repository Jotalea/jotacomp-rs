// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c (MIT); src/backend/backend.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! `paint_preprocess` (`picom.c:581-994`), `run_fade` (`picom.c:210-246`), the draw
//! callback (`picom.c:1445-1522`) and `paint_all_new` (`backend.c:129-472`).

use crate::config;
use crate::region::Region;
use crate::session::{get_time_ms, get_time_us, rc_region, Session};
use crate::win::*;
use std::collections::HashMap;
use std::rc::Rc;

impl Session {
    /// `run_fade`: returns whether fading is still in progress
    fn run_fade(&mut self, k: WinKey, steps: i64) -> bool {
        let st = self.mwr(k).state;
        if st == WinState::Mapped || st == WinState::Unmapped {
            return false;
        }
        if !self.win_should_fade(k) {
            let m = self.mw(k);
            m.opacity = m.opacity_target;
        }
        let m = self.mw(k);
        if m.opacity == m.opacity_target {
            return false;
        }
        if steps != 0 {
            if m.opacity < m.opacity_target {
                m.opacity = (m.opacity + config::FADE_IN_STEP * steps as f64).clamp(0.0, m.opacity_target);
            } else {
                m.opacity = (m.opacity - config::FADE_OUT_STEP * steps as f64).clamp(m.opacity_target, 1.0);
            }
        }
        true
    }

    /// `paint_preprocess`: returns the bottom-most window to paint (paint list via `prev_trans`)
    pub fn paint_preprocess(&mut self, fade_running: &mut bool, animation_running: &mut bool) -> Option<WinKey> {
        *fade_running = false;
        *animation_running = false;
        let now = get_time_ms();
        let steps;
        if self.fade_time != 0 {
            steps = (now - self.fade_time) / config::FADE_DELTA_MS;
        } else {
            self.fade_time = now;
            steps = 0;
        }
        self.fade_time += steps * config::FADE_DELTA_MS;
        if config::ANIMATIONS && self.animation_time == 0 {
            self.animation_time = now;
        }
        let delta_secs = (now - self.animation_time) as f64 / 1000.0;

        // ---- loop 1: animation step, fade, state transitions
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            if !self.wins.contains_key(k) {
                continue;
            }
            let (mode_old, was_painted, opacity_old) = {
                let m = self.mwr(k);
                (m.mode, m.to_paint, m.opacity)
            };
            let anim = {
                let m = self.mwr(k);
                config::ANIMATIONS && !m.animation_progress.is_nan() && m.animation_progress <= 0.999999999 && m.is_mapped_in_x()
            };
            if anim {
                self.animation_step(k, delta_secs, was_painted);
                *animation_running = true;
            }
            if self.run_fade(k, steps) {
                *fade_running = true;
            }
            if was_painted && self.mwr(k).opacity != opacity_old {
                self.add_damage_from_win(k);
            }
            if self.win_check_fade_finished(k) {
                continue;
            }
            let m = self.mw(k);
            m.mode = m.calc_mode();
            if was_painted && m.mode != mode_old {
                m.reg_ignore_valid = false;
            }
        }
        // picom.c:810: tests the pointer, so unconditional
        self.animation_time = now;

        // ---- loop 2: to_paint, reg_ignore, unredirect decision
        let mut last_reg_ignore: Rc<Region> = rc_region(Region::new());
        let mut unredir_possible = false;
        let mut is_highest = true;
        let mut reg_ignore_valid = true;
        let mut bottom: Option<WinKey> = None;
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            let was_painted = self.mwr(k).to_paint;
            if !reg_ignore_valid {
                self.mw(k).reg_ignore = None;
            }
            let to_paint = {
                let m = self.mwr(k);
                if m.state == WinState::Unmapped {
                    false
                } else if !m.ever_damaged && m.state != WinState::Unmapping && m.state != WinState::Destroying {
                    false
                } else if (m.g.x as i32 + m.g.width as i32) < 1
                    || (m.g.y as i32 + m.g.height as i32) < 1
                    || (m.g.x as i32) >= self.root_width
                    || (m.g.y as i32) >= self.root_height
                {
                    false
                } else if m.opacity * 255.0 < 1.0 && !m.blur_background {
                    false
                } else {
                    !m.flags_all(WIN_FLAGS_IMAGE_ERROR)
                }
            };
            if to_paint != was_painted {
                log::debug!("to_paint {} -> {} for {} (state {:?}, ever_damaged {}, opacity {})", was_painted, to_paint, self.win_name(k), self.mwr(k).state, self.mwr(k).ever_damaged, self.mwr(k).opacity);
                self.mw(k).reg_ignore_valid = false;
                self.add_damage_from_win(k);
            }
            if to_paint {
                if self.mwr(k).reg_ignore.is_none() {
                    self.mw(k).reg_ignore = Some(last_reg_ignore.clone());
                }
                let m = self.mwr(k);
                if m.mode != WinMode::Trans {
                    let tmp = if m.mode == WinMode::Solid {
                        m.bounding_shape_global_without_corners()
                    } else {
                        m.region_noframe_local_without_corners().intersect(&m.bounding_shape).translated(m.g.x as i32, m.g.y as i32)
                    };
                    last_reg_ignore = rc_region(tmp.union(&last_reg_ignore));
                }
                if config::UNREDIR_IF_POSSIBLE && is_highest && m.mode == WinMode::Solid && m.fullscreen && !m.unredir_if_possible_excluded {
                    unredir_possible = true;
                }
                if config::UNREDIR_IF_POSSIBLE && m.bypass_compositor && !m.unredir_if_possible_excluded {
                    unredir_possible = true;
                }
                let rank = bottom.map(|b| self.mwr(b).stacking_rank + 1).unwrap_or(0);
                let m = self.mw(k);
                m.prev_trans = bottom;
                m.stacking_rank = rank;
                bottom = Some(k);
                // redir_ignore is false for every type
                is_highest = false;
            }
            let m = self.mw(k);
            reg_ignore_valid = reg_ignore_valid && m.reg_ignore_valid;
            m.reg_ignore_valid = true;
            m.to_paint = to_paint;
        }

        if config::UNREDIR_IF_POSSIBLE && is_highest && !self.redirected {
            unredir_possible = true;
        } else if self.screen_is_off {
            unredir_possible = true;
        }
        if unredir_possible {
            if self.redirected {
                self.unredirect();
            }
        } else if !self.redirected {
            // Not fatal: if the backend cannot be created (a GPU reset still in progress, a
            // driver hiccup), stay unredirected and try again on the next frame. The screen
            // keeps working without effects instead of the compositor exiting.
            if let Err(e) = self.redirect_start() {
                log::error!("Failed to redirect the screen: {e}. Retrying on the next frame.");
            }
        }
        bottom
    }

    /// `handle_device_reset` (`backend.c:103-126`).
    fn handle_device_reset(&mut self) {
        log::error!("Device reset detected");
        // The C blocks for 5 s here and so do we: ARB_robustness has no reliable
        // "reset complete" signal, and rebuilding immediately tends to fail again.
        std::thread::sleep(std::time::Duration::from_secs(5));
        self.restart_backend("device reset");
    }

    /// Whether the GL context was lost, or the `--test-device-reset` hook says to pretend so.
    fn device_lost(&self) -> bool {
        if self.opts.test_device_reset > 0 && self.frames == self.opts.test_device_reset {
            log::warn!("--test-device-reset: pretending the GL context was lost");
            return true;
        }
        self.renderer.as_ref().map(|r| r.device_lost()).unwrap_or(false)
    }

    /// The per-window spring step (`picom.c:621-777`).
    fn animation_step(&mut self, k: WinKey, delta_secs: f64, was_painted: bool) {
        let m = self.mw(k);
        let neg_dx = m.animation_dest_center_x - m.animation_center_x;
        let neg_dy = m.animation_dest_center_y - m.animation_center_y;
        let neg_dw = m.animation_dest_w - m.animation_w;
        let neg_dh = m.animation_dest_h - m.animation_h;
        let mut stiffness = config::ANIMATION_STIFFNESS;
        if m.animation_is_tag & ANIM_IN_TAG == 0 {
            if m.animation_is_tag & ANIM_SLOW != 0 {
                stiffness = config::ANIMATION_STIFFNESS_TAG_CHANGE;
            } else if m.animation_is_tag & ANIM_FAST != 0 {
                stiffness = config::ANIMATION_STIFFNESS_TAG_CHANGE * 1.5;
            }
        }
        if m.state == WinState::Fading {
            let t = self.win_calc_opacity_target(k);
            self.mw(k).opacity_target = t;
        }
        let m = self.mw(k);
        let (c, mass) = (config::ANIMATION_DAMPENING, config::ANIMATION_WINDOW_MASS);
        let ax = (stiffness * neg_dx - c * m.animation_velocity_x) / mass;
        let ay = (stiffness * neg_dy - c * m.animation_velocity_y) / mass;
        let aw = (stiffness * neg_dw - c * m.animation_velocity_w) / mass;
        let ah = (stiffness * neg_dh - c * m.animation_velocity_h) / mass;
        m.animation_velocity_x += ax * delta_secs;
        m.animation_velocity_y += ay * delta_secs;
        m.animation_velocity_w += aw * delta_secs;
        m.animation_velocity_h += ah * delta_secs;
        let nx = m.animation_center_x + m.animation_velocity_x * delta_secs;
        let ny = m.animation_center_y + m.animation_velocity_y * delta_secs;
        let mut nw = m.animation_w + m.animation_velocity_w * delta_secs;
        let mut nh = m.animation_h + m.animation_velocity_h * delta_secs;
        if nh < 0.0 {
            nh = 0.0;
        }
        if nw < 0.0 {
            nw = 0.0;
        }
        if config::ANIMATION_CLAMPING {
            m.animation_center_x = nx.clamp(m.animation_center_x.min(m.animation_dest_center_x), m.animation_center_x.max(m.animation_dest_center_x));
            m.animation_center_y = ny.clamp(m.animation_center_y.min(m.animation_dest_center_y), m.animation_center_y.max(m.animation_dest_center_y));
            m.animation_w = nw.clamp(m.animation_w.min(m.animation_dest_w), m.animation_w.max(m.animation_dest_w));
            m.animation_h = nh.clamp(m.animation_h.min(m.animation_dest_h), m.animation_h.max(m.animation_dest_h));
        } else {
            m.animation_center_x = nx;
            m.animation_center_y = ny;
            m.animation_w = nw;
            m.animation_h = nh;
        }
        let old_g = m.g;
        let old_progress = m.animation_progress;
        let new_x = (m.animation_center_x - m.animation_w * 0.5).round();
        let new_y = (m.animation_center_y - m.animation_h * 0.5).round();
        let new_w = m.animation_w.round();
        let new_h = m.animation_h.round();
        let position_changed = new_x != old_g.x as f64 || new_y != old_g.y as f64;
        let size_changed = new_w != old_g.width as f64 || new_h != old_g.height as f64;
        let geometry_changed = position_changed || size_changed;
        if was_painted && geometry_changed {
            self.add_damage_from_win(k);
        }
        let m = self.mw(k);
        let x_dist = m.animation_dest_center_x - m.animation_center_x;
        let y_dist = m.animation_dest_center_y - m.animation_center_y;
        let w_dist = m.animation_dest_w - m.animation_w;
        let h_dist = m.animation_dest_h - m.animation_h;
        m.animation_progress = 1.0 - m.animation_inv_og_distance * (x_dist * x_dist + y_dist * y_dist + w_dist * w_dist + h_dist * h_dist).sqrt();
        if m.animation_progress < old_progress {
            m.animation_progress = old_progress;
        }
        m.g.x = new_x as i16;
        m.g.y = new_y as i16;
        m.g.width = new_w as u16;
        m.g.height = new_h as u16;
        // picom.c:738-748 (tag-change snapping): only for ANIM_SLOW/FAST tags
        if m.animation_is_tag > ANIM_IN_TAG
            && (((m.animation_is_tag & ANIM_FADE) != 0 && m.opacity_target == m.opacity)
                || ((m.g.width == 0 || m.g.height == 0) && (m.animation_dest_w == 0.0 || m.animation_dest_h == 0.0)))
        {
            m.g.x = m.pending_g.x;
            m.g.y = m.pending_g.y;
            if (config::ANIMATION_FOR_NEXT_TAG as u8) < (config::OpenWindowAnimation::Zoom as u8) {
                m.g.width = m.pending_g.width;
                m.g.height = m.pending_g.height;
            } else {
                m.g.width = 0;
                m.g.height = 0;
            }
        }
        if size_changed {
            self.win_on_win_size_change(k);
            let m = self.mw(k);
            m.bounding_shape = Region::rect(0, 0, m.widthb, m.heightb);
            m.clear_flags(WIN_FLAGS_PIXMAP_STALE);
            self.win_process_image_flags(k);
        }
        if was_painted && geometry_changed {
            self.add_damage_from_win(k);
            self.mw(k).reg_ignore_valid = false;
        }
        if self.mwr(k).animation_progress >= 0.999999999 {
            let t = self.win_calc_opacity_target(k);
            let m = self.mw(k);
            m.animation_progress = 1.0;
            m.animation_velocity_x = 0.0;
            m.animation_velocity_y = 0.0;
            m.animation_velocity_w = 0.0;
            m.animation_velocity_h = 0.0;
            m.opacity = t;
        }
    }

    /// `fade_timeout` (`picom.c:192-202`) in ms
    fn fade_timeout(&self) -> i64 {
        let now = get_time_ms();
        if config::FADE_DELTA_MS + self.fade_time < now {
            return 0;
        }
        (config::FADE_DELTA_MS + self.fade_time - now).clamp(0, config::FADE_DELTA_MS * 2)
    }

    /// `draw_callback_impl` (`picom.c:1445-1522`)
    pub fn draw_callback(&mut self) -> Result<(), String> {
        self.perf.start();
        self.handle_pending_updates()?;
        self.process_damage();
        self.perf.after_updates();
        if self.first_frame {
            let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
            for k in keys {
                if self.wins.contains_key(k) {
                    let _ = self.win_skip_fading(k);
                }
            }
        }
        let mut fade_running = false;
        let mut animation_running = false;
        let was_redirected = self.redirected;
        let bottom = self.paint_preprocess(&mut fade_running, &mut animation_running);
        self.perf.after_preprocess();
        if !was_redirected && self.redirected {
            log::debug!("Re-run draw_callback");
            return self.draw_callback();
        }
        // fade timer: one-shot, armed only when not already armed
        if !fade_running {
            self.fade_timer = None;
        } else if self.fade_timer.is_none() {
            self.fade_timer = Some(get_time_ms() + self.fade_timeout());
        }
        self.animation_timer_active = animation_running;
        if self.redirected {
            self.paint_all(bottom, false);
            self.first_frame = false;
        }
        if !fade_running {
            self.fade_time = 0;
        }
        if !animation_running {
            self.animation_time = 0;
        }
        self.redraw_needed = false;
        Ok(())
    }

    /// `get_damage` (`backend.c:27-49`), split in two. The C paints the union of the last
    /// `buffer age` frames' damage and presents the same region. The back texture we paint
    /// into is persistent, so only the current frame's damage (`.0`) needs painting; the
    /// accumulated region (`.1`; `None` = the whole screen, when the age is unknown) only
    /// needs to be copied to the window.
    fn get_damage(&self, all_damage: bool) -> (Region, Option<Region>) {
        let mut age = self.renderer.as_ref().map(|r| r.buffer_age()).unwrap_or(-1);
        if all_damage {
            age = -1;
        }
        let n = self.damage_ring.len();
        let current = self.damage_ring[self.damage_head].intersect(&self.screen_reg);
        if age < 1 || age as usize > n {
            return (current, None);
        }
        if age == 1 {
            return (current.clone(), Some(current));
        }
        let mut reg = Region::new();
        for i in 0..age as usize {
            reg.union_with(&self.damage_ring[(self.damage_head + i) % n]);
        }
        (current, Some(reg.intersect(&self.screen_reg)))
    }

    /// Grow `damage` for the blurred windows in `order` (bottom → top). Returns the region
    /// whose pixels change (`damage` plus the blur outputs it reaches) and the region those
    /// outputs read, which must be repainted for them to be computed.
    fn blur_expand(&self, damage: &Region, order: &[WinKey]) -> (Region, Region, HashMap<WinKey, Region>) {
        let mut dmg = damage.clone();
        let mut inputs = Region::new();
        let mut outs = HashMap::new();
        if !config::BLUR_METHOD_ACTIVE || self.opts.no_effects || !self.renderer.as_ref().unwrap().blur_enabled() {
            return (dmg, inputs, outs);
        }
        let (bw, bh) = self.renderer.as_ref().unwrap().blur_expand();
        for &k in order {
            let m = self.mwr(k);
            if !m.blur_background || m.mode != WinMode::Trans {
                continue;
            }
            let bound = m.bounding_shape_global();
            // damage within `expand` of the window, inside or outside it, changes its blur
            let out = dmg.resized(bw, bh).intersect(&bound);
            if out.is_empty() {
                continue;
            }
            inputs.union_with(&out.resized(bw, bh).intersect(&self.screen_reg));
            dmg.union_with(&out);
            outs.insert(k, out);
        }
        (dmg, inputs, outs)
    }

    /// `paint_all_new` (`backend.c:129-472`)
    pub fn paint_all(&mut self, t: Option<WinKey>, ignore_damage: bool) {
        self.frames = self.frames.wrapping_add(1);
        // `paint_all_new` checks the device status first (`backend.c:130-133`).
        if self.device_lost() {
            self.handle_device_reset();
            return;
        }
        let (reg_damage, accumulated) = if ignore_damage { (self.screen_reg.clone(), None) } else { self.get_damage(!config::USE_DAMAGE) };
        if reg_damage.is_empty() && accumulated.as_ref().is_some_and(|a| a.is_empty()) {
            self.perf.skipped += 1;
            return;
        }
        self.renderer.as_mut().unwrap().begin_frame();
        // paint list, bottom → top
        let mut order = Vec::new();
        let mut cur = t;
        while let Some(k) = cur {
            order.push(k);
            cur = self.mwr(k).prev_trans;
        }
        // Blur expands the damage/paint regions. The C (`backend.c:176-204`) grows the whole
        // damage by `expand × (number of painted windows)` twice, which turns any damage at
        // all into a full-screen repaint with full-screen blur passes. Deviation: grow it per
        // blurred window instead, bottom → top. Where damage reaches a blurred window, that
        // window's blur output changes within `expand` of it (added to the presented damage),
        // and computing that output reads `expand` further (`inputs`, added to the paint
        // region). Everything in the paint region is rebuilt from the wallpaper up, as in
        // the C, so the result is the same; only the area is smaller.
        let (reg_damage, inputs, blur_outs) = self.blur_expand(&reg_damage, &order);
        let reg_present = match accumulated {
            None => self.screen_reg.clone(),
            Some(a) if a == reg_damage => reg_damage.clone(),
            Some(a) => self.blur_expand(&a, &order).0,
        };
        let reg_paint = reg_damage.union(&inputs);
        // Pixels under an opaque window are only worth painting where a blur above reads
        // them. The C computes `reg_visible` and then ignores it for the GL backend.
        let mut reg_visible = self.screen_reg.clone();
        if let Some(t) = t {
            if let Some(ri) = &self.mwr(t).reg_ignore {
                reg_visible = reg_visible.subtract(ri);
            }
        }
        // background
        {
            let reg = reg_paint.intersect(&reg_visible.union(&inputs));
            if let Some(root) = &mut self.root_image {
                let r = self.renderer.as_mut().unwrap();
                r.compose(root, (0, 0), None, (self.root_width, self.root_height), &reg, true);
            } else {
                self.renderer.as_mut().unwrap().fill([0.0, 0.0, 0.0, 1.0], &reg);
            }
        }
        if log::log_enabled!(log::Level::Debug) {
            let mut order = Vec::new();
            let mut cur = t;
            while let Some(k) = cur {
                order.push(self.win_name(k));
                cur = self.mwr(k).prev_trans;
            }
            let stack: Vec<String> = self.stack.iter().map(|k| self.win_name(*k)).collect();
            log::debug!("paint order bottom->top {order:?}; stack top->bottom {stack:?}; damage {:?}", reg_damage.extents());
        }
        // windows, bottom → top
        for &k in &order {
            let m = self.mwr(k);
            let mut reg = m.bounding_shape_global().intersect(&reg_paint);
            if let Some(ri) = &m.reg_ignore {
                if !ri.is_empty() {
                    reg = reg.intersect(&self.screen_reg.subtract(ri).union(&inputs));
                }
            }
            if !reg.is_empty() {
                let out = blur_outs.get(&k);
                self.paint_window(k, &reg, out);
            }
        }
        // advance the damage ring
        let n = self.damage_ring.len();
        self.damage_head = (self.damage_head + n - 1) % n;
        self.damage_ring[self.damage_head].clear();
        self.perf.after_submit(reg_paint.area(), reg_present.area(), self.screen_reg.area());
        let r = self.renderer.as_mut().unwrap();
        r.present(&reg_present);
        let gpu_ns = r.gpu_ns.take();
        self.perf.after_present(gpu_ns);
        if self.opts.fake_vsync_us > 0 {
            let now = get_time_us();
            if self.last_present_us != 0 && now - self.last_present_us < self.opts.fake_vsync_us {
                std::thread::sleep(std::time::Duration::from_micros((self.opts.fake_vsync_us - (now - self.last_present_us)) as u64));
            }
            self.last_present_us = get_time_us();
        }
        if self.opts.trace_frames {
            self.trace_frame(t);
        }
    }

    /// One window of `paint_all_new` (`backend.c:245-456`). `reg_paint_in_bound` is already
    /// clipped to the window's bounding shape.
    fn paint_window(&mut self, k: WinKey, reg_paint_in_bound: &Region, blur_out: Option<&Region>) {
        let (opacity, corner_radius, border_width, is_animating, has_old) = {
            let m = self.mwr(k);
            let mut bw = m.g.border_width as i32;
            if bw == 0 {
                bw = m.frame_extents.left.min(m.frame_extents.right).min(m.frame_extents.bottom);
            }
            (
                m.opacity,
                m.corner_radius as f64,
                bw,
                0.0 < m.animation_progress && m.animation_progress < 1.0,
                m.old_win_image.is_some() || m.old_image_is_live,
            )
        };
        // Software GL copies the pixmap when it is bound, so a damaged window would keep
        // showing the contents it had at that moment.
        {
            let m = self.wins[k].m.as_mut().unwrap();
            if m.pixmap_damaged {
                m.pixmap_damaged = false;
                let r = self.renderer.as_mut().unwrap();
                if r.copies_pixmaps() {
                    if let Some(img) = m.win_image.as_ref() {
                        r.refresh_image(img);
                    }
                }
            }
        }
        if config::BLUR_METHOD_ACTIVE && !self.opts.no_effects && self.renderer.as_ref().unwrap().blur_enabled() {
            self.blur_window(k, reg_paint_in_bound, blur_out);
        }
        if opacity * 255.0 < 1.0 {
            return;
        }
        let (gx, gy, wb, hb) = {
            let m = self.mwr(k);
            (m.g.x as i32, m.g.y as i32, m.widthb, m.heightb)
        };
        let dest = (gx + wb, gy + hb);
        if !is_animating {
            let m = self.wins[k].m.as_mut().unwrap();
            let Some(img) = m.win_image.as_mut() else { return };
            img.opacity = opacity;
            img.corner_radius = corner_radius;
            img.border_width = if corner_radius != 0.0 { border_width } else { img.border_width };
            let r = self.renderer.as_mut().unwrap();
            r.compose(img, (gx, gy), None, dest, &reg_paint_in_bound, true);
            return;
        }
        // animating
        let (alpha_new, draw_old, alpha_old) = if has_old {
            let m = self.mwr(k);
            let mut is_focused = self.win_is_focused_raw(k);
            if !is_focused && m.focused && m.opacity_is_set {
                is_focused = true;
            }
            let resizing = m.g.width != m.pending_g.width || m.g.height != m.pending_g.height;
            let alpha_new = if is_focused {
                1.0
            } else if m.opacity >= 1.0 {
                1.0
            } else {
                m.animation_progress
            };
            (alpha_new, resizing && (!is_focused || !m.opacity_is_set), 1.0 - m.animation_progress)
        } else {
            (1.0, false, 0.0)
        };
        // process_window_for_painting(win_image, alpha_new)
        {
            let m = self.wins[k].m.as_mut().unwrap();
            if let Some(img) = m.win_image.as_mut() {
                img.opacity = alpha_new * opacity;
                img.corner_radius = corner_radius;
                img.border_width = if corner_radius != 0.0 { border_width } else { img.border_width };
                let r = self.renderer.as_mut().unwrap();
                r.compose(img, (gx, gy), None, dest, &reg_paint_in_bound, true);
            }
        }
        if draw_old {
            let m = self.wins[k].m.as_mut().unwrap();
            let old = if m.old_image_is_live { m.win_image.as_mut() } else { m.old_win_image.as_mut() };
            if let Some(img) = old {
                img.opacity = alpha_old * opacity;
                // old image gets border 0 / radius 0 (backend.c:389-399)
                img.corner_radius = 0.0;
                img.border_width = 0;
                let r = self.renderer.as_mut().unwrap();
                r.compose(img, (gx, gy), None, dest, &reg_paint_in_bound, true);
            }
        }
    }

    /// The blur part of `paint_all_new` (`backend.c:251-253`, `269-331`): bind the mask when
    /// needed, derive `blur_opacity` from the fade state, recompute the cached blur over
    /// `blur_out` (the part of the window whose blur inputs changed) and compose the cache
    /// over `reg_paint_in_bound`.
    fn blur_window(&mut self, k: WinKey, reg_paint_in_bound: &Region, blur_out: Option<&Region>) {
        // win_bind_mask (win.c:359-373). The C also builds a mask for plain rounded windows;
        // `compose` rounds the cached blur with the same SDF, so only shaped windows need one.
        let need_mask = {
            let m = self.mwr(k);
            m.mask_image.is_none() && m.bounding_shaped
        };
        let zero_size = {
            let m = self.mwr(k);
            m.widthb <= 0 || m.heightb <= 0
        };
        // A 0×0 mask FBO is incomplete; the C logs GL_INVALID_FRAMEBUFFER_OPERATION and draws
        // nothing for such a window. Skipping is output-identical and quieter.
        if zero_size {
            return;
        }
        if need_mask {
            let (wb, hb, shape, radius) = {
                let m = self.mwr(k);
                (m.widthb, m.heightb, m.bounding_shape.clone(), m.corner_radius as f64)
            };
            let r = self.renderer.as_mut().unwrap();
            match r.make_mask(wb, hb, &shape) {
                Ok(mut img) => {
                    img.corner_radius = radius;
                    self.mw(k).mask_image = Some(img);
                }
                Err(e) => log::error!("make_mask failed: {}", e.0),
            }
        }
        let m = self.mwr(k);
        if !(m.blur_background && (m.mode == WinMode::Trans || (config::BLUR_BACKGROUND_FRAME && m.mode == WinMode::FrameTrans))) {
            return;
        }
        let mut blur_opacity = 1.0;
        let div = |a: f64, b: f64| if b != 0.0 { a / b } else { 0.0 };
        if m.opacity < 1.0 / 255.0 {
            blur_opacity = 0.0;
        } else if m.state == WinState::Mapping {
            blur_opacity = div(m.opacity, m.opacity_target);
        } else if m.state == WinState::Unmapping || m.state == WinState::Destroying {
            blur_opacity = div(m.opacity, m.opacity_target_old);
        } else if m.state == WinState::Fading {
            if m.opacity < m.opacity_target && m.opacity_target_old < 1.0 / 255.0 {
                blur_opacity = div(m.opacity, m.opacity_target);
            } else if m.opacity > m.opacity_target && m.opacity_target < 1.0 / 255.0 {
                blur_opacity = div(m.opacity, m.opacity_target_old);
            }
        }
        let blur_opacity = blur_opacity.clamp(0.0, 1.0);
        // The up pass multiplies by the opacity, so at 0 it blends nothing: skip the passes.
        if m.mode != WinMode::Trans || blur_opacity <= 0.0 {
            return;
        }
        let (gx, gy, wb, hb, radius) = (m.g.x as i32, m.g.y as i32, m.widthb, m.heightb, m.corner_radius as f64);
        let fresh = !matches!(&m.blur_target, Some(t) if t.img.width == wb && t.img.height == hb);
        if fresh {
            self.win_release_blur_target(k);
            match self.renderer.as_mut().unwrap().new_blur_target(wb, hb) {
                Ok(t) => self.mw(k).blur_target = Some(t),
                Err(e) => {
                    log::error!("blur target failed: {}", e.0);
                    return;
                }
            }
        }
        // a fresh cache holds nothing: compute everything we are about to draw
        let compute = if fresh { reg_paint_in_bound.clone() } else { blur_out.map(|o| o.intersect(reg_paint_in_bound)).unwrap_or_default() };
        let wm = self.wins[k].m.as_mut().unwrap();
        let mask = wm.mask_image.as_ref();
        let target = wm.blur_target.as_mut().unwrap();
        let r = self.renderer.as_mut().unwrap();
        if !compute.is_empty() {
            r.blur_into(target, (gx, gy), &compute);
        }
        target.img.opacity = blur_opacity;
        // the mask carries the radius for shaped windows (`mask_factor`); otherwise the
        // window shader's own SDF rounds the cache
        target.img.corner_radius = if mask.is_some() { 0.0 } else { radius };
        r.compose(&target.img, (gx, gy), mask, (gx, gy), reg_paint_in_bound, false);
    }

    fn win_release_blur_target(&mut self, k: WinKey) {
        if let Some(t) = self.mw(k).blur_target.take() {
            if let Some(r) = self.renderer.as_mut() {
                r.release_blur_target(t);
            }
        }
    }

    fn trace_frame(&self, t: Option<WinKey>) {
        let now = get_time_ms();
        let mut cur = t;
        while let Some(k) = cur {
            let w = &self.wins[k];
            let m = w.m.as_ref().unwrap();
            println!(
                "TRACE {now} {:#x} {} {} {} {} {:.4} {:.6}",
                w.id, m.g.x, m.g.y, m.g.width, m.g.height, m.opacity, m.animation_progress
            );
            cur = m.prev_trans;
        }
    }
}
