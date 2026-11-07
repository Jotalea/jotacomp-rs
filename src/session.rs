// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c, src/win.c (MIT); src/x.c, src/event.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

#![allow(dead_code)]
//! `session_t` and the window lifecycle: a port of the parts of `src/picom.c` and
//! `src/win.c` that this configuration reaches. Every function carries the C name it
//! mirrors; state transitions are justified by the cited C lines.

use crate::config;
use crate::region::{Rect, Region};
use crate::render::{Image, Renderer};
use crate::rules::{self, Cond, MatchCtx, Rules};
use crate::win::*;
use crate::x::atoms::{WinType, NUM_WINTYPES};
use crate::x::props;
use crate::x::visual::VisualCache;
use crate::x::XConn;
use slotmap::SlotMap;
use std::collections::HashMap;
use std::rc::Rc;
use x11rb::connection::Connection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, EventMask, MapState, Window, WindowClass};

pub const ROOT_FLAGS_SCREEN_CHANGE: u32 = 1;
pub const ROOT_FLAGS_CONFIGURED: u32 = 2;

/// Debug-only switches (the "small debug set" the spec allows). All default to off.
#[derive(Default, Clone)]
pub struct DebugOpts {
    pub trace_frames: bool,
    /// disable fading, animations, opacity rules, corners and blur — for M2 differential tests
    pub no_effects: bool,
    /// emulate vsync pacing (µs per frame) in nested servers without swap control
    pub fake_vsync_us: i64,
    /// pretend the GPU context was lost just before frame N, to exercise the recovery path
    pub test_device_reset: u64,
    /// log per-frame timings every 120 frames (`perf.rs`); also `JOTACOMP_PERF=1`
    pub perf: bool,
}

/// `get_time_ms` (`picom.c:112`): CLOCK_MONOTONIC in ms.
pub fn get_time_ms() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain clock_gettime into a valid struct.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as i64 * 1000 + ts.tv_nsec as i64 / 1_000_000
}

pub fn get_time_us() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain clock_gettime into a valid struct.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as i64 * 1_000_000 + ts.tv_nsec as i64 / 1000
}

pub struct Session {
    pub last_present_us: i64,
    /// frames presented since start; only used by `--test-device-reset`
    pub frames: u64,
    pub x: XConn,
    pub visuals: VisualCache,
    pub renderer: Option<Renderer>,
    pub rules: Rules,
    pub opts: DebugOpts,
    pub perf: crate::perf::Perf,

    pub wins: SlotMap<WinKey, Win>,
    /// `ps->window_stack`: index 0 is the topmost window
    pub stack: Vec<WinKey>,
    /// `ps->windows`: id → key (entries removed at destroy_win_start)
    pub by_id: HashMap<Window, WinKey>,
    /// client window → frame key, for `find_toplevel`
    pub by_client: HashMap<Window, WinKey>,

    pub overlay: Window,
    pub reg_win: Window,
    pub root_width: i32,
    pub root_height: i32,
    pub screen_reg: Region,

    pub redirected: bool,
    pub first_frame: bool,
    pub server_grabbed: bool,
    pub pending_updates: bool,
    pub redraw_needed: bool,
    pub quit: bool,
    pub root_flags: u32,
    pub screen_is_off: bool,

    pub active_win: Option<WinKey>,
    pub active_leader: Window,

    pub root_image: Option<Image>,
    pub damage_ring: Vec<Region>,
    /// `ps->damage` as an index into `damage_ring`
    pub damage_head: usize,
    pub damaged_region: xfixes::Region,
    /// windows with a DamageNotify since the last `process_damage`
    pub damaged_wins: Vec<WinKey>,
    pub expose_rects: Vec<Rect>,

    pub fade_time: i64,
    pub animation_time: i64,
    /// one-shot fade timer deadline (ms), `ev_timer fade_timer`
    pub fade_timer: Option<i64>,
    pub animation_timer_active: bool,

    pub randr_monitors: Vec<Rect>,
    pub tracked_atoms: Vec<Atom>,
    /// `wintype_option[t].focus`: true except unknown/normal/utility (`config.c:397-418`)
    pub wintype_focus: [bool; NUM_WINTYPES],
}

impl Session {
    // ------------------------------------------------------------------ setup

    /// `session_init` (`picom.c:1570-2082`), the parts that apply.
    pub fn new(opts: DebugOpts) -> Result<Session, String> {
        let x = XConn::connect().map_err(|e| format!("{e:?}"))?;
        let conn = &x.conn;
        let root = x.root;
        // root event mask, early (picom.c:1674-1680)
        conn.change_window_attributes(
            root,
            &xproto::ChangeWindowAttributesAux::new().event_mask(
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE,
            ),
        )
        .map_err(|e| format!("{e}"))?
        .check()
        .map_err(|e| format!("root event mask: {e}"))?;

        let damaged_region = conn.generate_id().map_err(|e| format!("{e}"))?;
        conn.xfixes_create_region(damaged_region, &[]).map_err(|e| format!("{e}"))?;

        // register_cm (picom.c:1063-1177)
        let reg_win = conn.generate_id().map_err(|e| format!("{e}"))?;
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            reg_win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::COPY_FROM_PARENT,
            x.screen().root_visual,
            &xproto::CreateWindowAux::new(),
        )
        .map_err(|e| format!("{e}"))?
        .check()
        .map_err(|e| format!("create reg_win: {e}"))?;
        let string: Atom = AtomEnum::STRING.into();
        for (atom, utf8) in [(x.atoms.WM_NAME, false), (x.atoms._NET_WM_NAME, true), (x.atoms.WM_ICON_NAME, false)] {
            let ty = if utf8 { x.atoms.UTF8_STRING } else { string };
            let _ = conn.change_property8(xproto::PropMode::REPLACE, reg_win, atom, ty, b"jotacomp");
        }
        let _ = conn.change_property8(xproto::PropMode::REPLACE, reg_win, x.atoms.WM_CLASS, string, b"jotacomp\0jotacomp\0");
        let _ = conn.change_property32(
            xproto::PropMode::REPLACE,
            reg_win,
            x.atoms._NET_WM_PID,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        );
        let cm_atom = x.atoms.cm_selection;
        let owner = conn
            .get_selection_owner(cm_atom)
            .map_err(|e| format!("{e}"))?
            .reply()
            .map_err(|e| format!("{e}"))?
            .owner;
        if owner != x11rb::NONE {
            return Err("Another composite manager is already running".into());
        }
        conn.set_selection_owner(reg_win, cm_atom, x11rb::CURRENT_TIME).map_err(|e| format!("{e}"))?;

        // init_overlay (picom.c:1182-1222)
        let overlay = conn
            .composite_get_overlay_window(root)
            .map_err(|e| format!("{e}"))?
            .reply()
            .map_err(|e| format!("{e}"))?
            .overlay_win;
        if overlay != x11rb::NONE {
            let _ = conn.shape_mask(shape::SO::SET, shape::SK::BOUNDING, overlay, 0, 0, x11rb::NONE);
            let _ = conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, xproto::ClipOrdering::UNSORTED, overlay, 0, 0, &[]);
            let _ = conn.change_window_attributes(overlay, &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::EXPOSURE));
            let _ = conn.unmap_window(overlay);
        }

        // RandR: the C reads monitors once (no select_input); we also subscribe (deviation 6).
        if x.randr_present {
            let _ = conn.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE);
        }

        let visuals = VisualCache::new(&x).map_err(|e| format!("{e}"))?;
        let (root_width, root_height) = (x.root_width as i32, x.root_height as i32);
        let tracked_atoms = Rules::tracked_atoms(&x.atoms).to_vec();
        let mut wintype_focus = [true; NUM_WINTYPES];
        for t in [WinType::Unknown, WinType::Normal, WinType::Utility] {
            wintype_focus[t as usize] = false;
        }
        let perf_on = opts.perf || std::env::var_os("JOTACOMP_PERF").is_some_and(|v| !v.is_empty() && v != "0");
        let mut s = Session {
            perf: crate::perf::Perf::new(perf_on),
            last_present_us: 0,
            frames: 0,
            x,
            visuals,
            renderer: None,
            rules: Rules::from_config(),
            opts,
            wins: SlotMap::with_key(),
            stack: Vec::new(),
            by_id: HashMap::new(),
            by_client: HashMap::new(),
            overlay,
            reg_win,
            root_width,
            root_height,
            screen_reg: Region::rect(0, 0, root_width, root_height),
            redirected: false,
            first_frame: false,
            server_grabbed: false,
            pending_updates: false,
            redraw_needed: false,
            quit: false,
            root_flags: 0,
            screen_is_off: false,
            active_win: None,
            active_leader: 0,
            root_image: None,
            damage_ring: Vec::new(),
            damage_head: 0,
            damaged_region,
            damaged_wins: Vec::new(),
            expose_rects: Vec::new(),
            fade_time: 0,
            animation_time: 0,
            fade_timer: None,
            animation_timer_active: false,
            randr_monitors: Vec::new(),
            tracked_atoms,
            wintype_focus,
        };
        s.update_randr_monitors();

        // initial window scan under a grab (picom.c:2028-2073); x_discard_events (picom.c:2041)
        // drops the CreateNotify events already queued for the windows the scan will add.
        s.grab_server()?;
        while let Ok(Some(_)) = s.x.conn.poll_for_event() {}
        let tree = s.x.conn.query_tree(root).map_err(|e| format!("{e}"))?.reply().map_err(|e| format!("{e}"))?;
        for (i, c) in tree.children.iter().enumerate() {
            let below = if i > 0 { tree.children[i - 1] } else { 0 };
            s.add_win_above(*c, below);
        }
        s.ungrab_server();
        s.pending_updates = true;
        Ok(s)
    }

    fn grab_server(&mut self) -> Result<(), String> {
        self.x.conn.grab_server().map_err(|e| format!("{e}"))?.check().map_err(|e| format!("grab: {e}"))?;
        self.server_grabbed = true;
        Ok(())
    }
    fn ungrab_server(&mut self) {
        // no `.check()`: that is a round trip per frame, and the flush at the end of the
        // loop iteration sends it
        let _ = self.x.conn.ungrab_server();
        self.server_grabbed = false;
    }

    /// `x_update_randr_monitors` (`x.c:792-816`)
    pub fn update_randr_monitors(&mut self) {
        self.randr_monitors.clear();
        if !config::ANIMATIONS || !self.x.randr_present {
            return;
        }
        if let Some(r) = self.x.conn.randr_get_monitors(self.x.root, true).ok().and_then(|c| c.reply().ok()) {
            for m in r.monitors {
                self.randr_monitors.push(Rect::new(m.x as i32, m.y as i32, m.width as i32, m.height as i32));
            }
        }
    }

    // ------------------------------------------------------------------ small helpers

    pub fn mw(&mut self, k: WinKey) -> &mut ManagedWin {
        self.wins[k].m.as_mut().expect("managed window")
    }
    pub fn mwr(&self, k: WinKey) -> &ManagedWin {
        self.wins[k].m.as_ref().expect("managed window")
    }
    pub fn is_managed(&self, k: WinKey) -> bool {
        self.wins.get(k).map(|w| w.managed()).unwrap_or(false)
    }
    pub fn win_name(&self, k: WinKey) -> String {
        match self.wins.get(k) {
            Some(w) => match &w.m {
                Some(m) => format!("{:#x} ({})", w.id, m.name.as_deref().unwrap_or("")),
                None => format!("{:#x} (unmanaged)", w.id),
            },
            None => "?".into(),
        }
    }

    /// `queue_redraw` (`picom.c:155`)
    pub fn queue_redraw(&mut self) {
        self.redraw_needed = true;
    }
    /// `add_damage` (`picom.c:171`): dropped while unredirected
    pub fn add_damage(&mut self, reg: &Region) {
        if !self.redirected || reg.is_empty() {
            return;
        }
        let h = self.damage_head;
        self.damage_ring[h].union_with(reg);
    }
    /// `add_damage_from_win` (`win.c:286`)
    pub fn add_damage_from_win(&mut self, k: WinKey) {
        let ext = self.mwr(k).extents();
        self.add_damage(&ext);
    }
    /// `force_repaint` (`picom.c:1052`)
    pub fn force_repaint(&mut self) {
        self.queue_redraw();
        let r = self.screen_reg.clone();
        self.add_damage(&r);
    }

    // ------------------------------------------------------------------ lookup

    /// `find_win` (`win.c:2737`): hash lookup by toplevel id (managed or not)
    pub fn find_win(&self, id: Window) -> Option<WinKey> {
        if id == 0 {
            return None;
        }
        self.by_id.get(&id).copied()
    }
    /// `find_managed_win` (`win.c:2751`)
    pub fn find_managed_win(&self, id: Window) -> Option<WinKey> {
        self.find_win(id).filter(|k| self.wins[*k].managed())
    }
    /// `find_toplevel` (`win.c:2768`): the frame whose recorded client is `id`. The C scans
    /// every window; this runs on every PropertyNotify, so it is a map here.
    pub fn find_toplevel(&self, id: Window) -> Option<WinKey> {
        if id == 0 {
            return None;
        }
        let k = *self.by_client.get(&id)?;
        match self.wins.get(k) {
            Some(w) if w.m.as_ref().is_some_and(|m| m.client_win == id) => Some(k),
            _ => None,
        }
    }
    /// `find_managed_window_or_parent` (`win.c:2795`): walk up the tree
    pub fn find_managed_window_or_parent(&self, mut wid: Window) -> Option<WinKey> {
        while wid != 0 && wid != self.x.root {
            if let Some(k) = self.find_win(wid) {
                return if self.wins[k].managed() { Some(k) } else { None };
            }
            let r = self.x.conn.query_tree(wid).ok().and_then(|c| c.reply().ok())?;
            wid = r.parent;
        }
        None
    }
    /// `find_win_all` (`picom.c:143`)
    pub fn find_win_all(&self, wid: Window) -> Option<WinKey> {
        if wid == 0 || wid == 1 /* PointerRoot */ || wid == self.x.root || wid == self.overlay {
            return None;
        }
        self.find_managed_win(wid)
            .or_else(|| self.find_toplevel(wid))
            .or_else(|| self.find_managed_window_or_parent(wid))
    }

    // ------------------------------------------------------------------ stacking

    fn stack_pos(&self, k: WinKey) -> usize {
        self.stack.iter().position(|x| *x == k).expect("window in stack")
    }
    /// `win_stack_find_next_managed`: first managed window below `k`
    fn next_managed_below(&self, k: WinKey) -> Option<WinKey> {
        let p = self.stack_pos(k);
        self.stack[p + 1..].iter().copied().find(|x| self.wins[*x].managed())
    }
    /// `restack_win` (`win.c:2327`): move `k` so it is directly above `next` (None = bottom)
    fn restack_win(&mut self, k: WinKey, next: Option<WinKey>) {
        log::debug!("restack {} above {:?}", self.win_name(k), next.map(|n| self.win_name(n)));
        if self.wins[k].managed() {
            let nb = self.next_managed_below(k);
            let m = self.mw(k);
            m.reg_ignore_valid = false;
            m.reg_ignore = None;
            if let Some(nb) = nb {
                let m = self.mw(nb);
                m.reg_ignore = None;
                m.reg_ignore_valid = false;
            }
        }
        let p = self.stack_pos(k);
        self.stack.remove(p);
        let at = match next {
            Some(n) => self.stack_pos(n),
            None => self.stack.len(),
        };
        self.stack.insert(at, k);
        if self.wins[k].managed() {
            self.add_damage_from_win(k);
        }
    }
    /// `restack_above` (`win.c:2368`)
    pub fn restack_above(&mut self, k: WinKey, below: Window) {
        let p = self.stack_pos(k);
        let old_below = self.stack.get(p + 1).map(|x| self.wins[*x].id).unwrap_or(0);
        if old_below == below {
            return;
        }
        let next = if below == 0 {
            None
        } else {
            match self.find_win(below) {
                Some(n) => Some(n),
                None => {
                    log::error!("Failed to found new below window {below:#x}");
                    return;
                }
            }
        };
        self.restack_win(k, next);
    }
    pub fn restack_bottom(&mut self, k: WinKey) {
        self.restack_above(k, 0);
    }
    /// `restack_top` (`win.c:2402`)
    pub fn restack_top(&mut self, k: WinKey) {
        if self.stack.first() == Some(&k) {
            return;
        }
        let top = self.stack[0];
        self.restack_win(k, Some(top));
    }

    // ------------------------------------------------------------------ creation

    /// `add_win` (`win.c:1600`): insert at stack index `at`
    fn add_win(&mut self, id: Window, at: usize) -> WinKey {
        if self.by_id.contains_key(&id) {
            log::debug!("add_win: {id:#x} already known");
        }
        let k = self.wins.insert(Win { id, is_new: true, destroyed: false, m: None });
        self.stack.insert(at, k);
        // like the C's HASH_ADD after a duplicate: the new entry shadows the old in the hash
        // only if the old one is not managed (fill_win resolves the duplicate)
        if !self.by_id.get(&id).map(|e| self.wins[*e].managed()).unwrap_or(false) {
            self.by_id.insert(id, k);
        }
        self.pending_updates = true;
        k
    }
    pub fn add_win_top(&mut self, id: Window) -> WinKey {
        self.add_win(id, 0)
    }
    /// `add_win_above` (`win.c:1625`)
    pub fn add_win_above(&mut self, id: Window, below: Window) -> Option<WinKey> {
        match self.find_win(below) {
            None => {
                if self.stack.is_empty() {
                    Some(self.add_win_top(id))
                } else {
                    None
                }
            }
            Some(b) => {
                let p = self.stack_pos(b);
                Some(self.add_win(id, p))
            }
        }
    }

    /// `fill_win` (`win.c:1646-1852`); runs inside the grab.
    pub fn fill_win(&mut self, k: WinKey) {
        let id = self.wins[k].id;
        debug_assert!(self.wins[k].is_new);
        self.wins[k].is_new = false;
        if id == self.overlay {
            return;
        }
        // "Window added multiple times" (win.c:1743-1749): keep the existing managed window
        // and drop this duplicate from the stack.
        if let Some(existing) = self.by_id.get(&id).copied() {
            if existing != k && self.wins[existing].managed() {
                log::debug!("Window {id:#x} added multiple times");
                let p = self.stack_pos(k);
                self.stack.remove(p);
                self.wins.remove(k);
                return;
            }
        }
        let conn = &self.x.conn;
        let a = match conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()) {
            Some(a) => a,
            None => return,
        };
        if a.map_state == MapState::UNVIEWABLE {
            return;
        }
        if a.class == WindowClass::INPUT_ONLY {
            return; // stays unmanaged, kept for stacking
        }
        let g = match conn.get_geometry(id).ok().and_then(|c| c.reply().ok()) {
            Some(g) => g,
            None => {
                log::error!("Failed to get geometry of window {id:#x}");
                return;
            }
        };
        let pending_g = Geometry { x: g.x, y: g.y, width: g.width, height: g.height, border_width: g.border_width };
        let dmg = match conn.generate_id() {
            Ok(d) => d,
            Err(_) => return,
        };
        if conn
            .damage_create(dmg, id, damage::ReportLevel::NON_EMPTY)
            .map_err(|e| e.to_string()).and_then(|c| c.check().map_err(|e| e.to_string()))
            .is_err()
        {
            log::error!("Failed to create damage for {id:#x}");
            return;
        }
        let evmask = self.determine_evmask(id, EvMode::Frame);
        let _ = conn.change_window_attributes(id, &xproto::ChangeWindowAttributesAux::new().event_mask(evmask));
        if self.x.shape_present {
            let _ = conn.shape_select_input(id, true);
        }
        let frame_has_alpha = self.visuals.has_alpha(a.visual);
        let attrs = Attrs { map_state: a.map_state, override_redirect: a.override_redirect, visual: a.visual, class: a.class };
        let mut m = ManagedWin::new(attrs, pending_g, dmg, frame_has_alpha);
        m.set_flags(
            WIN_FLAGS_CLIENT_STALE | WIN_FLAGS_SIZE_STALE | WIN_FLAGS_POSITION_STALE | WIN_FLAGS_PROPERTY_STALE | WIN_FLAGS_FACTOR_CHANGED,
        );
        let at = &self.x.atoms;
        m.set_properties_stale(&[
            at._NET_WM_WINDOW_TYPE,
            at._NET_WM_WINDOW_OPACITY,
            at._NET_FRAME_EXTENTS,
            at.WM_NAME,
            at._NET_WM_NAME,
            at.WM_CLASS,
            at.WM_WINDOW_ROLE,
            at._COMPTON_SHADOW,
            at.WM_CLIENT_LEADER,
            at.WM_TRANSIENT_FOR,
        ]);
        self.wins[k].m = Some(m);
    }

    /// `handle_new_windows` (`picom.c:1351-1369`)
    pub fn handle_new_windows(&mut self) {
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].is_new).collect();
        for k in keys {
            self.fill_win(k);
            if let Some(m) = &mut self.wins[k].m {
                if m.a.map_state == MapState::VIEWABLE {
                    m.set_flags(WIN_FLAGS_MAPPED);
                    m.ever_damaged = true;
                }
            }
        }
    }

    // ------------------------------------------------------------------ event masks / client

    /// `determine_evmask` (`picom.c:294-314`); FOCUS_CHANGE never added (use-ewmh-active-win)
    pub fn determine_evmask(&self, wid: Window, mode: EvMode) -> EventMask {
        let mut m = EventMask::NO_EVENT;
        let frame_viewable = || self.find_managed_win(wid).map(|k| self.mwr(k).a.map_state == MapState::VIEWABLE).unwrap_or(false);
        let client_viewable = || self.find_toplevel(wid).map(|k| self.mwr(k).a.map_state == MapState::VIEWABLE).unwrap_or(false);
        if mode == EvMode::Frame || frame_viewable() {
            m |= EventMask::PROPERTY_CHANGE | EventMask::SUBSTRUCTURE_NOTIFY;
        }
        if mode == EvMode::Client || client_viewable() {
            m |= EventMask::PROPERTY_CHANGE;
        }
        m
    }

    /// `find_client_win` (`win.c:1506`): DFS for WM_STATE
    fn find_client_win(&self, w: Window) -> Window {
        if props::has_prop(&self.x, w, self.x.atoms.WM_STATE) {
            return w;
        }
        let Some(r) = self.x.conn.query_tree(w).ok().and_then(|c| c.reply().ok()) else { return 0 };
        for c in r.children {
            let ret = self.find_client_win(c);
            if ret != 0 {
                return ret;
            }
        }
        0
    }

    /// `win_recheck_client` (`win.c:1539`)
    pub fn win_recheck_client(&mut self, k: WinKey) {
        let id = self.wins[k].id;
        self.mw(k).wmwin = false;
        let mut cw = self.find_client_win(id);
        if cw == 0 {
            cw = id;
            let or = self.mwr(k).a.override_redirect;
            self.mw(k).wmwin = !or;
        }
        let old = self.mwr(k).client_win;
        if old != 0 && old != cw {
            self.win_unmark_client(k);
        }
        self.win_mark_client(k, cw);
    }

    /// `win_mark_client` (`win.c:1437-1482`)
    pub fn win_mark_client(&mut self, k: WinKey, client: Window) {
        let m = self.mw(k);
        m.client_win = client;
        m.state_props_stale = true;
        self.by_client.insert(client, k);
        if self.mwr(k).a.map_state != MapState::VIEWABLE {
            return;
        }
        let mask = self.determine_evmask(client, EvMode::Client);
        if self
            .x
            .conn
            .change_window_attributes(client, &xproto::ChangeWindowAttributesAux::new().event_mask(mask))
            .map_err(|e| e.to_string()).and_then(|c| c.check().map_err(|e| e.to_string()))
            .is_err()
        {
            log::error!("Failed to change event mask of window {client:#x}");
        }
        self.win_update_wintype(k);
        self.win_update_frame_extents(k, client);
        self.win_update_leader(k);
        self.win_update_name(k);
        self.win_update_class(k);
        self.win_update_role(k);
        self.refresh_state_props(k);
        self.win_on_factor_change(k);
        if let Some(r) = self.x.conn.get_window_attributes(client).ok().and_then(|c| c.reply().ok()) {
            let alpha = self.visuals.has_alpha(r.visual);
            self.mw(k).client_has_alpha = alpha;
        } else {
            log::error!("Failed to get client window attributes for {client:#x}");
        }
    }

    /// `win_unmark_client` (`win.c:1490`)
    pub fn win_unmark_client(&mut self, k: WinKey) {
        let client = self.mwr(k).client_win;
        self.mw(k).client_win = 0;
        if self.by_client.get(&client) == Some(&k) {
            self.by_client.remove(&client);
        }
        let mask = self.determine_evmask(client, EvMode::Unknown);
        let _ = self.x.conn.change_window_attributes(client, &xproto::ChangeWindowAttributesAux::new().event_mask(mask));
    }

    /// Cached `_NET_WM_STATE_FULLSCREEN` / `_NET_WM_BYPASS_COMPOSITOR` (NOTES.md deviation 9;
    /// `win_is_fullscreen_xcb` `win.c:2829-2850`, `win_is_bypassing_compositor` `win.c:2951`).
    pub fn refresh_state_props(&mut self, k: WinKey) {
        if !self.mwr(k).state_props_stale {
            return;
        }
        let client = self.mwr(k).client_win;
        let at = &self.x.atoms;
        let mut fullscreen = false;
        let mut bypass = false;
        let mut gtk = None;
        if client != 0 {
            // three requests in flight at once, one round trip
            let c_st = self.x.conn.get_property(false, client, at._NET_WM_STATE, AtomEnum::ATOM, 0, 12).ok();
            let c_bc = self.x.conn.get_property(false, client, at._NET_WM_BYPASS_COMPOSITOR, AtomEnum::CARDINAL, 0, 1).ok();
            let c_gtk = self.x.conn.get_property(false, client, at._GTK_FRAME_EXTENTS, AtomEnum::CARDINAL, 0, 0).ok();
            if let Some(r) = c_st.and_then(|c| c.reply().ok()) {
                if r.type_ == Atom::from(AtomEnum::ATOM) && r.format == 32 {
                    fullscreen = r.value32().map(|mut it| it.any(|a| a == at._NET_WM_STATE_FULLSCREEN)).unwrap_or(false);
                }
            }
            if let Some(r) = c_bc.and_then(|c| c.reply().ok()) {
                if r.type_ == Atom::from(AtomEnum::CARDINAL) && r.format == 32 {
                    bypass = r.value32().and_then(|mut it| it.next()) == Some(1);
                }
            }
            gtk = c_gtk.and_then(|c| c.reply().ok()).map(|r| r.type_ == Atom::from(AtomEnum::CARDINAL));
        }
        let m = self.mw(k);
        m.fullscreen = fullscreen;
        m.bypass_compositor = bypass;
        m.gtk_frame_extents_cardinal = gtk;
        m.state_props_stale = false;
    }

    // ------------------------------------------------------------------ properties

    /// `wid_get_prop_wintype` + `win_update_wintype` (`win.c:952-968`, `1408-1428`)
    pub fn win_update_wintype(&mut self, k: WinKey) {
        let client = self.mwr(k).client_win;
        let old = self.mwr(k).window_type;
        let at = &self.x.atoms;
        let mut t = WinType::Unknown;
        let vals = props::get_prop_u32s(&self.x, client, at._NET_WM_WINDOW_TYPE, AtomEnum::ATOM.into(), 32);
        'outer: for v in vals {
            for j in 1..NUM_WINTYPES {
                if at.wintypes[j] == v {
                    t = WinType::from_index(j);
                    break 'outer;
                }
            }
        }
        if t == WinType::Unknown {
            let or = self.mwr(k).a.override_redirect;
            t = if or || !props::has_prop(&self.x, client, at.WM_TRANSIENT_FOR) { WinType::Normal } else { WinType::Dialog };
        }
        self.mw(k).window_type = t;
        if t != old {
            self.win_on_factor_change(k);
        }
    }

    /// `win_update_frame_extents` (`win.c:2145-2181`)
    pub fn win_update_frame_extents(&mut self, k: WinKey, client: Window) {
        let v = props::get_prop_u32s(&self.x, client, self.x.atoms._NET_FRAME_EXTENTS, AtomEnum::CARDINAL.into(), 4);
        if v.len() == 4 {
            let mut e = [v[0] as i64, v[1] as i64, v[2] as i64, v[3] as i64];
            if e.iter().any(|x| *x > i32::MAX as i64) {
                log::warn!("Your window manager sets a absurd _NET_FRAME_EXTENTS value");
                e = [0; 4];
            }
            let new = Margin { left: e[0] as i32, right: e[1] as i32, top: e[2] as i32, bottom: e[3] as i32 };
            let m = self.mw(k);
            if new != m.frame_extents {
                m.frame_extents = new;
                m.reg_ignore_valid = false;
            }
        }
    }

    /// `win_update_name` (`win.c:874-908`): 1 = changed, 0 = unchanged/no client, -1 = none
    pub fn win_update_name(&mut self, k: WinKey) -> i32 {
        let client = self.mwr(k).client_win;
        if client == 0 {
            return 0;
        }
        let at = &self.x.atoms;
        let mut new = props::get_text_prop(&self.x, client, at._NET_WM_NAME).and_then(|v| v.into_iter().next());
        if new.is_none() {
            new = props::get_text_prop(&self.x, client, at.WM_NAME).and_then(|v| v.into_iter().next());
        }
        let m = self.mw(k);
        match new {
            None => {
                m.name = None;
                -1
            }
            Some(n) => {
                let changed = m.name.as_deref() != Some(n.as_str());
                m.name = Some(n);
                if changed { 1 } else { 0 }
            }
        }
    }

    /// `win_update_class` (`win.c:1937-1972`): frees both fields first, then re-reads
    pub fn win_update_class(&mut self, k: WinKey) -> bool {
        let client = self.mwr(k).client_win;
        if client == 0 {
            return false;
        }
        {
            let m = self.mw(k);
            m.class_instance = None;
            m.class_general = None;
        }
        let Some(strs) = props::get_text_prop(&self.x, client, self.x.atoms.WM_CLASS) else { return false };
        let m = self.mw(k);
        m.class_instance = strs.first().cloned();
        if strs.len() > 1 {
            m.class_general = Some(strs[1].clone());
        }
        true
    }

    /// `win_update_role` (`win.c:910-934`)
    pub fn win_update_role(&mut self, k: WinKey) -> i32 {
        let client = self.mwr(k).client_win;
        if client == 0 {
            return 0;
        }
        let new = props::get_text_prop(&self.x, client, self.x.atoms.WM_WINDOW_ROLE).and_then(|v| v.into_iter().next());
        let m = self.mw(k);
        let changed = new != m.role;
        m.role = new;
        if changed { 1 } else { 0 }
    }

    /// `wid_get_opacity_prop` + `win_update_opacity_prop` (`win.c:970-987`, `2123-2140`)
    pub fn win_update_opacity_prop(&mut self, k: WinKey) {
        let id = self.wins[k].id;
        let client = self.mwr(k).client_win;
        let atom = self.x.atoms._NET_WM_WINDOW_OPACITY;
        let get = |w: Window| props::get_prop_u32s(&self.x, w, atom, AtomEnum::CARDINAL.into(), 1).first().copied();
        let mut v = get(id);
        if v.is_none() && !(config::DETECT_CLIENT_OPACITY && client != 0 && id == client) && client != 0 {
            v = get(client);
        }
        let m = self.mw(k);
        m.has_opacity_prop = v.is_some();
        m.opacity_prop = v.unwrap_or(0xffff_ffff);
    }

    /// `win_update_properties` (`win.c:429-475`)
    pub fn win_update_properties(&mut self, k: WinKey) {
        let at = self.x.atoms_copy();
        if self.mw(k).fetch_and_unset_property_stale(at._NET_WM_WINDOW_TYPE) {
            self.win_update_wintype(k);
        }
        if self.mw(k).fetch_and_unset_property_stale(at._NET_WM_WINDOW_OPACITY) {
            self.win_update_opacity_prop(k);
            self.win_update_opacity_target(k);
        }
        if self.mw(k).fetch_and_unset_property_stale(at._NET_FRAME_EXTENTS) {
            let client = self.mwr(k).client_win;
            self.win_update_frame_extents(k, client);
            self.add_damage_from_win(k);
        }
        let n1 = self.mw(k).fetch_and_unset_property_stale(at.WM_NAME);
        let n2 = self.mw(k).fetch_and_unset_property_stale(at._NET_WM_NAME);
        if (n1 || n2) && self.win_update_name(k) == 1 {
            self.mw(k).set_flags(WIN_FLAGS_FACTOR_CHANGED);
        }
        if self.mw(k).fetch_and_unset_property_stale(at.WM_CLASS) && self.win_update_class(k) {
            self.mw(k).set_flags(WIN_FLAGS_FACTOR_CHANGED);
        }
        if self.mw(k).fetch_and_unset_property_stale(at.WM_WINDOW_ROLE) && self.win_update_role(k) == 1 {
            self.mw(k).set_flags(WIN_FLAGS_FACTOR_CHANGED);
        }
        let _ = self.mw(k).fetch_and_unset_property_stale(at._COMPTON_SHADOW);
        let l1 = self.mw(k).fetch_and_unset_property_stale(at.WM_CLIENT_LEADER);
        let l2 = self.mw(k).fetch_and_unset_property_stale(at.WM_TRANSIENT_FOR);
        if l1 || l2 {
            self.win_update_leader(k);
        }
        let m = self.mw(k);
        m.stale_props.clear();
        m.clear_flags(WIN_FLAGS_PROPERTY_STALE);
    }

    // ------------------------------------------------------------------ leader / focus

    /// `win_update_leader` (`win.c:1886`): WM_TRANSIENT_FOR wins over WM_CLIENT_LEADER
    pub fn win_update_leader(&mut self, k: WinKey) {
        let client = self.mwr(k).client_win;
        let at = &self.x.atoms;
        let mut leader = 0;
        if config::DETECT_TRANSIENT {
            leader = props::get_prop_u32s(&self.x, client, at.WM_TRANSIENT_FOR, AtomEnum::WINDOW.into(), 1).first().copied().unwrap_or(0);
        }
        if config::DETECT_CLIENT_LEADER && leader == 0 {
            leader = props::get_prop_u32s(&self.x, client, at.WM_CLIENT_LEADER, AtomEnum::WINDOW.into(), 1).first().copied().unwrap_or(0);
        }
        self.win_set_leader(k, leader);
    }

    /// `win_set_leader` (`win.c:1857-1881`)
    fn win_set_leader(&mut self, k: WinKey, nleader: Window) {
        if self.mwr(k).leader == nleader {
            return;
        }
        let cache_leader_old = self.win_get_leader(k);
        self.mw(k).leader = nleader;
        for w in self.wins.values_mut() {
            if let Some(m) = &mut w.m {
                m.cache_leader = 0;
            }
        }
        let cache_leader = self.win_get_leader(k);
        if self.win_is_focused_raw(k) && cache_leader_old != cache_leader {
            self.active_leader = cache_leader;
            self.group_on_factor_change(cache_leader_old);
            self.group_on_factor_change(cache_leader);
        }
        self.win_on_factor_change(k);
    }

    /// `win_get_leader_raw` (`win.c:1909-1931`)
    fn win_get_leader_raw(&mut self, k: WinKey, recursions: u32) -> Window {
        let (cache, client, leader) = {
            let m = self.mwr(k);
            (m.cache_leader, m.client_win, m.leader)
        };
        if cache == 0 && (client != 0 || leader != 0) {
            let mut cl = if leader != 0 { leader } else { client };
            if cl != client {
                if let Some(wp) = self.find_toplevel(cl) {
                    if recursions > 20 {
                        return 0;
                    }
                    cl = self.win_get_leader_raw(wp, recursions + 1);
                }
            }
            self.mw(k).cache_leader = cl;
        }
        self.mwr(k).cache_leader
    }
    pub fn win_get_leader(&mut self, k: WinKey) -> Window {
        self.win_get_leader_raw(k, 0)
    }

    /// `win_is_focused_raw` (`win.c:2969`)
    pub fn win_is_focused_raw(&self, k: WinKey) -> bool {
        self.mwr(k).a.map_state == MapState::VIEWABLE && self.active_win == Some(k)
    }

    /// `group_on_factor_change` (`win.c:163`)
    fn group_on_factor_change(&mut self, leader: Window) {
        if leader == 0 {
            return;
        }
        let keys: Vec<WinKey> = self.by_id.values().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            if self.win_get_leader(k) == leader {
                self.win_on_factor_change(k);
            }
        }
    }
    /// `group_is_focused` (`win.c:202`)
    fn group_is_focused(&mut self, leader: Window) -> bool {
        if leader == 0 {
            return false;
        }
        let keys: Vec<WinKey> = self.by_id.values().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            if self.win_get_leader(k) == leader && self.win_is_focused_raw(k) {
                return true;
            }
        }
        false
    }

    /// `win_update_focused` (`win.c:133-156`)
    fn win_update_focused(&mut self, k: WinKey) {
        let mut focused = self.win_is_focused_raw(k);
        let id = self.wins[k].id;
        let (wt, wmwin, client, viewable) = {
            let m = self.mwr(k);
            (m.window_type, m.wmwin, m.client_win, m.a.map_state == MapState::VIEWABLE)
        };
        if self.wintype_focus[wt as usize]
            || (config::MARK_WMWIN_FOCUSED && wmwin)
            || (config::MARK_OVREDIR_FOCUSED && id == client && !wmwin)
            || (viewable && self.match_list(k, &self.rules.focus_exclude))
        {
            focused = true;
        }
        let track_leader = config::DETECT_TRANSIENT || config::DETECT_CLIENT_LEADER;
        if track_leader && self.active_leader != 0 && self.win_get_leader(k) == self.active_leader {
            focused = true;
        }
        self.mw(k).focused = focused;
    }

    /// `win_on_focus_change` (`win.c:1975-2001`)
    fn win_on_focus_change(&mut self, k: WinKey) {
        let leader = self.win_get_leader(k);
        if self.win_is_focused_raw(k) && leader != self.active_leader {
            let old = self.active_leader;
            self.active_leader = leader;
            self.group_on_factor_change(old);
            self.group_on_factor_change(leader);
        } else if !self.win_is_focused_raw(k) && leader != 0 && leader == self.active_leader && !self.group_is_focused(leader) {
            self.active_leader = 0;
            self.group_on_factor_change(leader);
        }
        self.win_on_factor_change(k);
    }

    /// `win_set_focused` (`win.c:2004-2022`): never unfocuses
    pub fn win_set_focused(&mut self, k: WinKey) {
        if self.mwr(k).a.map_state != MapState::VIEWABLE {
            return;
        }
        if self.win_is_focused_raw(k) {
            return;
        }
        let old = self.active_win;
        self.active_win = Some(k);
        if let Some(o) = old {
            if self.is_managed(o) {
                self.win_on_focus_change(o);
            }
        }
        self.win_on_focus_change(k);
    }

    /// `update_ewmh_active_win` + `recheck_focus` (`picom.c:322-346`)
    pub fn recheck_focus(&mut self) {
        let wid = props::get_prop_u32s(&self.x, self.x.root, self.x.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW.into(), 1)
            .first()
            .copied()
            .unwrap_or(0);
        log::debug!("recheck_focus: _NET_ACTIVE_WINDOW = {wid:#x}, resolved = {:?}", self.find_win_all(wid).map(|k| self.win_name(k)));
        if let Some(k) = self.find_win_all(wid) {
            self.win_set_focused(k);
        }
    }

    // ------------------------------------------------------------------ rules

    /// Build a `MatchCtx` and evaluate a list (`c2_match`).
    pub fn match_list(&self, k: WinKey, list: &[Cond]) -> bool {
        let m = self.mwr(k);
        let client = m.client_win;
        let x = &self.x;
        let gtk = m.gtk_frame_extents_cardinal;
        let gtk_atom = self.x.atoms._GTK_FRAME_EXTENTS;
        let prop = move |atom: Atom| -> Option<bool> {
            if client == 0 {
                return None;
            }
            if atom == gtk_atom {
                return gtk;
            }
            let r = x.conn.get_property(false, client, atom, AtomEnum::CARDINAL, 0, 0).ok()?.reply().ok()?;
            Some(r.type_ == Atom::from(AtomEnum::CARDINAL))
        };
        let ctx = MatchCtx {
            class_general: m.class_general.as_deref(),
            name: m.name.as_deref(),
            window_type: m.window_type,
            raw_focused: self.win_is_focused_raw(k),
            prop_exists_cardinal: &prop,
            atoms: &self.x.atoms,
        };
        rules::list_match(list, &ctx)
    }

    /// `win_update_opacity_rule` (`win.c:1334-1349`)
    fn win_update_opacity_rule(&mut self, k: WinKey) {
        if self.mwr(k).a.map_state != MapState::VIEWABLE {
            return;
        }
        let m = self.mwr(k);
        let client = m.client_win;
        let x = &self.x;
        let gtk = m.gtk_frame_extents_cardinal;
        let gtk_atom = self.x.atoms._GTK_FRAME_EXTENTS;
        let prop = move |atom: Atom| -> Option<bool> {
            if client == 0 {
                return None;
            }
            if atom == gtk_atom {
                return gtk;
            }
            let r = x.conn.get_property(false, client, atom, AtomEnum::CARDINAL, 0, 0).ok()?.reply().ok()?;
            Some(r.type_ == Atom::from(AtomEnum::CARDINAL))
        };
        let ctx = MatchCtx {
            class_general: m.class_general.as_deref(),
            name: m.name.as_deref(),
            window_type: m.window_type,
            raw_focused: self.win_is_focused_raw(k),
            prop_exists_cardinal: &prop,
            atoms: &self.x.atoms,
        };
        let hit = if self.opts.no_effects { None } else { rules::opacity_rule_match(&self.rules.opacity_rules, &ctx) };
        let m = self.mw(k);
        match hit {
            Some(v) => {
                m.opacity_set = v as f64 / 100.0;
                m.opacity_is_set = true;
            }
            None => {
                m.opacity_set = 1.0;
                m.opacity_is_set = false;
            }
        }
    }

    /// `win_determine_blur_background` (`win.c:1287-1306`)
    fn win_determine_blur_background(&mut self, k: WinKey) {
        if self.mwr(k).a.map_state != MapState::VIEWABLE {
            return;
        }
        let mut new = crate::config::BLUR_METHOD_ACTIVE && !self.opts.no_effects;
        if new && self.match_list(k, &self.rules.blur_background_exclude) {
            new = false;
        }
        // win_set_blur_background (`win.c:1271-1282`)
        if self.mwr(k).blur_background != new {
            self.mw(k).blur_background = new;
            self.add_damage_from_win(k);
        }
    }

    /// `win_determine_rounded_corners` (`win.c:1311-1327`)
    fn win_determine_rounded_corners(&mut self, k: WinKey) {
        let radius = if config::CORNER_RADIUS == 0 || self.opts.no_effects {
            0
        } else if self.mwr(k).fullscreen || self.match_list(k, &self.rules.rounded_corners_exclude) {
            0
        } else {
            config::CORNER_RADIUS
        };
        self.mw(k).corner_radius = radius;
    }

    /// `win_calc_opacity_target` (`win.c:1043-1080`)
    pub fn win_calc_opacity_target(&self, k: WinKey) -> f64 {
        let m = self.mwr(k);
        match m.state {
            WinState::Unmapped | WinState::Unmapping | WinState::Destroying => return 0.0,
            _ => {}
        }
        let mut opacity = 1.0;
        if m.has_opacity_prop {
            opacity = m.opacity_prop as f64 / 0xffff_ffffu32 as f64;
        } else if m.opacity_is_set {
            opacity = m.opacity_set;
        } else if !self.opts.no_effects {
            if self.win_is_focused_raw(k) {
                opacity = config::ACTIVE_OPACITY;
            } else if !m.focused {
                opacity = config::INACTIVE_OPACITY;
            }
        }
        if config::INACTIVE_OPACITY_OVERRIDE && !m.focused {
            opacity = config::INACTIVE_OPACITY;
        }
        // 1e-6 absorbs a `_NET_WM_WINDOW_OPACITY` of 0.99 stored as a u32 (0.98999999…)
        if opacity >= config::OPACITY_SOLID_THRESHOLD - 1e-6 {
            opacity = 1.0;
        }
        opacity
    }

    /// `win_should_fade` (`win.c:1085`)
    pub fn win_should_fade(&self, k: WinKey) -> bool {
        if self.opts.no_effects {
            return false;
        }
        if self.mwr(k).fade_excluded {
            return false;
        }
        config::FADING
    }
    /// `win_should_animate` (`win.c:1100`)
    pub fn win_should_animate(&self, k: WinKey) -> bool {
        if !config::ANIMATIONS || self.opts.no_effects {
            return false;
        }
        !self.match_list(k, &self.rules.animation_exclude)
    }

    /// `win_on_factor_change` (`win.c:1356-1380`)
    pub fn win_on_factor_change(&mut self, k: WinKey) {
        self.win_update_focused(k);
        self.refresh_state_props(k);
        self.win_determine_blur_background(k);
        self.win_determine_rounded_corners(k);
        let mode = self.mwr(k).calc_mode();
        self.mw(k).mode = mode;
        self.win_update_opacity_rule(k);
        if self.mwr(k).a.map_state == MapState::VIEWABLE {
            let ex = self.match_list(k, &self.rules.unredir_if_possible_exclude);
            self.mw(k).unredir_if_possible_excluded = ex;
        }
        let fe = self.match_list(k, &self.rules.fade_exclude);
        self.mw(k).fade_excluded = fe;
        self.win_update_opacity_target(k);
        self.mw(k).reg_ignore_valid = false;
    }

    /// `win_update_opacity_target` (`win.c:2683-2732`)
    pub fn win_update_opacity_target(&mut self, k: WinKey) {
        let old = self.mwr(k).opacity_target;
        let new = self.win_calc_opacity_target(k);
        let m = self.mw(k);
        m.opacity_target = new;
        if old == new {
            return;
        }
        match m.state {
            WinState::Mapped => {
                m.opacity_target_old = old;
                m.state = WinState::Fading;
            }
            WinState::Mapping => {
                if m.opacity >= m.opacity_target {
                    // map_win_finish then FADING
                    m.in_openclose = false;
                    m.opacity_target_old = old.max(m.opacity);
                    m.state = WinState::Fading;
                }
            }
            WinState::Fading => {
                if (m.opacity < old && m.opacity > m.opacity_target) || (m.opacity > old && m.opacity < m.opacity_target) {
                    m.opacity_target_old = old;
                }
            }
            _ => {}
        }
        if !self.redirected {
            let _ = self.win_skip_fading(k);
        }
    }

    // ------------------------------------------------------------------ geometry / shape

    /// `win_on_win_size_change` (`win.c:1385-1403`)
    pub fn win_on_win_size_change(&mut self, k: WinKey) {
        let m = self.mw(k);
        m.widthb = m.g.width as i32 + m.g.border_width as i32 * 2;
        m.heightb = m.g.height as i32 + m.g.border_width as i32 * 2;
        m.set_flags(WIN_FLAGS_IMAGES_STALE);
        self.win_release_mask(k);
        // The C sets `pending_updates` here; its callers either run inside
        // `handle_pending_updates` already or (`animation_step`) refresh the images directly,
        // and the flag cost a server grab on every animation frame.
    }

    /// `win_update_bounding_shape` (`win.c:2049-2118`)
    pub fn win_update_bounding_shape(&mut self, k: WinKey) {
        let id = self.wins[k].id;
        if self.x.shape_present {
            // win_bounding_shaped (`win.c:936-950`)
            let shaped = self.x.conn.shape_query_extents(id).ok().and_then(|c| c.reply().ok()).map(|r| r.bounding_shaped).unwrap_or(false);
            self.mw(k).bounding_shaped = shaped;
        }
        let local = self.mwr(k).region_local();
        self.mw(k).bounding_shape = local;
        if self.mwr(k).bounding_shaped {
            if let Some(r) = self.x.conn.shape_get_rectangles(id, shape::SK::BOUNDING).ok().and_then(|c| c.reply().ok()) {
                let bw = self.mwr(k).g.border_width as i32;
                let mut br = Region::new();
                for xr in r.rectangles {
                    br.union_rect(Rect::new(xr.x as i32 + bw, xr.y as i32 + bw, xr.width as i32, xr.height as i32));
                }
                let m = self.mw(k);
                m.bounding_shape = m.bounding_shape.intersect(&br);
            }
        }
        // rounded_corners heuristic: only read by an unused predicate; not ported
        let m = self.mw(k);
        m.set_flags(WIN_FLAGS_IMAGES_STALE);
        self.win_release_mask(k);
        self.win_on_factor_change(k);
    }

    // ------------------------------------------------------------------ images

    /// `win_bind_pixmap` (`win.c:335-357`)
    fn win_bind_pixmap(&mut self, k: WinKey) -> bool {
        debug_assert!(self.mwr(k).win_image.is_none());
        let id = self.wins[k].id;
        let Ok(pixmap) = self.x.conn.generate_id() else { return false };
        if let Err(e) = self.x.conn.composite_name_window_pixmap(id, pixmap).map_err(|e| e.to_string()).and_then(|c| c.check().map_err(|e| e.to_string())) {
            log::error!("Failed to get named pixmap for window {id:#x}: {e}");
            return false;
        }
        let visual = self.mwr(k).a.visual;
        let Some(r) = self.renderer.as_mut() else { return false };
        match r.bind_pixmap(&self.x, &mut self.visuals, pixmap, visual, true) {
            Ok(img) => {
                log::debug!("Bound pixmap {pixmap:#x} ({}x{}) for {id:#x}", img.width, img.height);
                let m = self.mw(k);
                m.win_image = Some(img);
                m.clear_flags(WIN_FLAGS_PIXMAP_NONE);
                true
            }
            Err(e) => {
                log::error!("Failed to bind pixmap of {id:#x}: {}", e.0);
                self.mw(k).set_flags(WIN_FLAGS_IMAGE_ERROR);
                let _ = self.x.conn.free_pixmap(pixmap);
                false
            }
        }
    }
    fn release_img(&mut self, img: Image) {
        if let Some(r) = self.renderer.as_mut() {
            if let Some(p) = r.release_image(img) {
                let _ = self.x.conn.free_pixmap(p);
            }
        }
    }
    /// `win_release_pixmap` (`win.c:300`): writes the flag directly (window may be destroying)
    pub fn win_release_pixmap(&mut self, k: WinKey) {
        if let Some(img) = self.mw(k).win_image.take() {
            self.release_img(img);
        }
        self.mw(k).flags |= WIN_FLAGS_PIXMAP_NONE;
    }
    pub fn win_release_oldpixmap(&mut self, k: WinKey) {
        self.mw(k).old_image_is_live = false;
        if let Some(img) = self.mw(k).old_win_image.take() {
            self.release_img(img);
        }
    }
    /// Releases the mask and the blur cache: both are invalidated by the same events.
    pub fn win_release_mask(&mut self, k: WinKey) {
        if let Some(img) = self.mw(k).mask_image.take() {
            self.release_img(img);
        }
        if let Some(t) = self.mw(k).blur_target.take() {
            if let Some(r) = self.renderer.as_mut() {
                r.release_blur_target(t);
            }
        }
    }
    /// `win_release_images` (`win.c:401-418`)
    pub fn win_release_images(&mut self, k: WinKey) {
        if !self.mwr(k).flags_all(WIN_FLAGS_PIXMAP_NONE) {
            self.win_release_pixmap(k);
            self.win_release_oldpixmap(k);
        }
        self.win_release_mask(k);
    }

    /// `win_process_image_flags` (`win.c:783-835`)
    pub fn win_process_image_flags(&mut self, k: WinKey) {
        if matches!(self.mwr(k).state, WinState::Unmapped | WinState::Destroying | WinState::Unmapping) {
            return;
        }
        if self.mwr(k).flags_any(WIN_FLAGS_IMAGES_STALE) && !self.mwr(k).flags_all(WIN_FLAGS_IMAGE_ERROR) && self.renderer.is_some() {
            if self.mwr(k).flags_all(WIN_FLAGS_PIXMAP_STALE) {
                if !self.mwr(k).flags_all(WIN_FLAGS_PIXMAP_NONE) {
                    self.win_release_pixmap(k);
                }
                self.win_bind_pixmap(k);
            }
            // SHADOW_STALE: shadows are off; nothing to bind
        }
        if self.mwr(k).flags_any(WIN_FLAGS_IMAGES_STALE) {
            self.mw(k).clear_flags(WIN_FLAGS_IMAGES_STALE);
        }
    }

    // ------------------------------------------------------------------ lifecycle

    /// `map_win_start` (`win.c:2608-2678`)
    pub fn map_win_start(&mut self, k: WinKey) {
        log::debug!("Mapping {} state={:?}", self.win_name(k), self.mwr(k).state);
        self.mw(k).dwm_mask = 0; // commit 9aa681a
        if self.mwr(k).a.class == WindowClass::INPUT_ONLY {
            return;
        }
        let st = self.mwr(k).state;
        if st != WinState::Unmapped && st != WinState::Unmapping {
            log::warn!("Mapping an already mapped window {}", self.win_name(k));
            return;
        }
        if st == WinState::Unmapping {
            let _ = self.win_skip_fading(k);
            self.add_damage_from_win(k);
        }
        let m = self.mw(k);
        m.a.map_state = MapState::VIEWABLE;
        m.mode = m.calc_mode();
        m.state = WinState::Mapping;
        m.opacity_target_old = 0.0;
        let t = self.win_calc_opacity_target(k);
        let m = self.mw(k);
        m.opacity_target = t;
        m.set_flags(WIN_FLAGS_PIXMAP_STALE);
        if !self.redirected {
            let _ = self.win_skip_fading(k);
        }
    }

    /// `unmap_win_start` (`win.c:2477-2546`)
    pub fn unmap_win_start(&mut self, k: WinKey) {
        log::debug!("Unmapping {} state={:?}", self.win_name(k), self.mwr(k).state);
        self.mw(k).dwm_mask |= ANIM_UNMAP;
        if self.mwr(k).state == WinState::Destroying {
            log::warn!("Trying to undestroy a window?");
        }
        let was_damaged = self.mwr(k).ever_damaged;
        self.mw(k).ever_damaged = false;
        let st = self.mwr(k).state;
        if st == WinState::Unmapping || st == WinState::Unmapped {
            if self.mwr(k).flags_all(WIN_FLAGS_MAPPED) {
                self.mw(k).clear_flags(WIN_FLAGS_MAPPED);
            } else {
                log::warn!("Trying to unmapping an already unmapped window {}", self.win_name(k));
            }
            return;
        }
        {
            let m = self.mw(k);
            m.a.map_state = MapState::UNMAPPED;
            m.state = WinState::Unmapping;
            m.opacity_target_old = m.opacity_target.max(m.opacity_target_old);
        }
        let t = self.win_calc_opacity_target(k);
        self.mw(k).opacity_target = t;
        if config::ANIMATIONS && !self.opts.no_effects && config::ANIMATION_FOR_UNMAP_WINDOW != config::OpenWindowAnimation::None {
            self.mw(k).dwm_mask = ANIM_UNMAP;
            self.init_animation(k);
            let m = self.mw(k);
            let x_dist = m.animation_dest_center_x - m.animation_center_x;
            let y_dist = m.animation_dest_center_y - m.animation_center_y;
            let w_dist = m.animation_dest_w - m.animation_w;
            let h_dist = m.animation_dest_h - m.animation_h;
            m.animation_inv_og_distance = 1.0 / (x_dist * x_dist + y_dist * y_dist + w_dist * w_dist + h_dist * h_dist).sqrt();
            if m.animation_inv_og_distance.is_infinite() {
                m.animation_inv_og_distance = 0.0;
            }
            m.animation_progress = 0.0;
            self.win_release_oldpixmap(k);
        }
        if !self.redirected || !was_damaged {
            let _ = self.win_skip_fading(k);
        }
    }

    /// `unmap_win_finish` (`win.c:2218-2253`)
    fn unmap_win_finish(&mut self, k: WinKey) {
        {
            let m = self.mw(k);
            m.reg_ignore_valid = false;
            m.state = WinState::Unmapped;
        }
        if self.renderer.is_some() && !self.mwr(k).flags_all(WIN_FLAGS_PIXMAP_NONE) {
            self.win_release_pixmap(k);
            self.win_release_oldpixmap(k);
        }
        let m = self.mw(k);
        m.animation_velocity_x = 0.0;
        m.animation_velocity_y = 0.0;
        m.animation_velocity_w = 0.0;
        m.animation_velocity_h = 0.0;
        m.animation_progress = 1.0;
        m.clear_flags(WIN_FLAGS_IMAGE_ERROR);
        m.set_flags(WIN_FLAGS_POSITION_STALE);
        m.set_flags(WIN_FLAGS_SIZE_STALE);
    }

    /// `destroy_win_start` (`win.c:2415-2475`): returns true if the window was freed
    pub fn destroy_win_start(&mut self, k: WinKey) -> bool {
        let id = self.wins[k].id;
        self.by_id.remove(&id);
        self.wins[k].destroyed = true;
        let unmapped = self.wins[k].m.as_ref().map(|m| m.state == WinState::Unmapped).unwrap_or(true);
        if !self.wins[k].managed() || unmapped {
            self.destroy_win_finish(k);
            return true;
        }
        {
            let m = self.mw(k);
            m.clear_flags(WIN_FLAGS_IMAGES_STALE);
        }
        if self.mwr(k).flags_any(WIN_FLAGS_SIZE_STALE | WIN_FLAGS_POSITION_STALE) {
            self.add_damage_from_win(k);
        }
        let m = self.mw(k);
        m.clear_flags(WIN_FLAGS_SIZE_STALE | WIN_FLAGS_POSITION_STALE | WIN_FLAGS_PROPERTY_STALE | WIN_FLAGS_FACTOR_CHANGED | WIN_FLAGS_CLIENT_STALE);
        m.state = WinState::Destroying;
        m.a.map_state = MapState::UNMAPPED;
        m.in_openclose = true;
        if !self.redirected {
            return self.win_skip_fading(k);
        }
        false
    }

    /// `destroy_win_finish` (`win.c:2257-2319`): removes from the stack and frees
    fn destroy_win_finish(&mut self, k: WinKey) {
        let next = if self.wins[k].managed() { self.next_managed_below(k) } else { None };
        if self.wins[k].managed() {
            if self.mwr(k).state != WinState::Unmapped {
                self.unmap_win_finish(k);
            }
            self.win_release_mask(k);
            if let Some(n) = next {
                let m = self.mw(n);
                m.reg_ignore = None;
                m.reg_ignore_valid = false;
            }
            if self.active_win == Some(k) {
                self.active_win = None;
            }
            let client = self.mwr(k).client_win;
            if client != 0 && self.by_client.get(&client) == Some(&k) {
                self.by_client.remove(&client);
            }
            // free_win_res: destroy the damage object, drop images
            let dmg = self.mwr(k).damage;
            let _ = self.x.conn.damage_destroy(dmg);
            if let Some(img) = self.mw(k).win_image.take() {
                self.release_img(img);
            }
            if let Some(img) = self.mw(k).old_win_image.take() {
                self.release_img(img);
            }
            for w in self.wins.values_mut() {
                if let Some(m) = &mut w.m {
                    if m.prev_trans == Some(k) {
                        m.prev_trans = None;
                    }
                }
            }
        }
        let p = self.stack_pos(k);
        self.stack.remove(p);
        let id = self.wins[k].id;
        if self.by_id.get(&id) == Some(&k) {
            self.by_id.remove(&id);
        }
        self.wins.remove(k);
    }

    /// `win_check_fade_finished` (`win.c:2553-2570`): true if the window was freed
    pub fn win_check_fade_finished(&mut self, k: WinKey) -> bool {
        let (st, op, tgt) = {
            let m = self.mwr(k);
            (m.state, m.opacity, m.opacity_target)
        };
        if st == WinState::Mapped || st == WinState::Unmapped {
            return false;
        }
        if op == tgt {
            match st {
                WinState::Unmapping => self.unmap_win_finish(k),
                WinState::Destroying => {
                    self.destroy_win_finish(k);
                    return true;
                }
                WinState::Mapping => {
                    let m = self.mw(k);
                    m.in_openclose = false;
                    m.state = WinState::Mapped;
                }
                WinState::Fading => self.mw(k).state = WinState::Mapped,
                _ => {}
            }
        }
        false
    }

    /// `win_skip_fading` (`win.c:2576-2584`)
    pub fn win_skip_fading(&mut self, k: WinKey) -> bool {
        let st = self.mwr(k).state;
        if st == WinState::Mapped || st == WinState::Unmapped {
            return false;
        }
        let m = self.mw(k);
        m.opacity = m.opacity_target;
        self.win_check_fade_finished(k)
    }

    /// `win_process_update_flags` (`win.c:636-781`)
    pub fn win_process_update_flags(&mut self, k: WinKey) {
        let was_visible = self.mwr(k).is_real_visible();
        if self.mwr(k).flags_all(WIN_FLAGS_MAPPED) {
            self.map_win_start(k);
            self.mw(k).clear_flags(WIN_FLAGS_MAPPED);
        }
        if !self.mwr(k).is_real_visible() {
            return;
        }
        if self.mwr(k).flags_all(WIN_FLAGS_CLIENT_STALE) {
            self.win_recheck_client(k);
            self.mw(k).clear_flags(WIN_FLAGS_CLIENT_STALE);
        }
        let mut damaged = false;
        if self.mwr(k).flags_any(WIN_FLAGS_SIZE_STALE | WIN_FLAGS_POSITION_STALE) {
            if was_visible {
                self.add_damage_from_win(k);
            }
            if self.win_should_animate(k) {
                self.win_update_bounding_shape(k);
                {
                    let m = self.mw(k);
                    if !was_visible
                        && m.g.x == m.pending_g.x
                        && m.g.y == m.pending_g.y
                        && m.g.width == m.pending_g.width
                        && m.g.height == m.pending_g.height
                    {
                        m.dwm_mask |= ANIM_NEXT_TAG;
                    }
                }
                if !was_visible || self.mwr(k).dwm_mask != 0 {
                    self.init_animation(k);
                    let m = self.mw(k);
                    // ANIM_SPECIAL_MINIMIZE is never set (d6197fa)
                    m.animation_dest_center_x = m.pending_g.x as f64 + m.pending_g.width as f64 * 0.5;
                    m.animation_dest_center_y = m.pending_g.y as f64 + m.pending_g.height as f64 * 0.5;
                    m.animation_dest_w = m.pending_g.width as f64;
                    m.animation_dest_h = m.pending_g.height as f64;
                    m.g.x = (m.animation_center_x - m.animation_w * 0.5).round() as i16;
                    m.g.y = (m.animation_center_y - m.animation_h * 0.5).round() as i16;
                    m.g.width = m.animation_w.round() as u16;
                    m.g.height = m.animation_h.round() as u16;
                } else {
                    let m = self.mw(k);
                    m.animation_is_tag = ANIM_IN_TAG;
                    m.animation_dest_center_x = m.pending_g.x as f64 + m.pending_g.width as f64 * 0.5;
                    m.animation_dest_center_y = m.pending_g.y as f64 + m.pending_g.height as f64 * 0.5;
                    m.animation_dest_w = m.pending_g.width as f64;
                    m.animation_dest_h = m.pending_g.height as f64;
                }
                let m = self.mw(k);
                m.dwm_mask = 0;
                m.g.border_width = m.pending_g.border_width;
                let x_dist = m.animation_dest_center_x - m.animation_center_x;
                let y_dist = m.animation_dest_center_y - m.animation_center_y;
                let w_dist = m.animation_dest_w - m.animation_w;
                let h_dist = m.animation_dest_h - m.animation_h;
                m.animation_inv_og_distance = 1.0 / (x_dist * x_dist + y_dist * y_dist + w_dist * w_dist + h_dist * h_dist).sqrt();
                if m.animation_inv_og_distance.is_infinite() {
                    m.animation_inv_og_distance = 0.0;
                }
                if m.reg_ignore_valid {
                    // snapshot old_win_image (clone of the current image); see paint.rs
                    self.win_release_oldpixmap(k);
                    self.snapshot_old_image(k);
                }
                self.mw(k).animation_progress = 0.0;
            } else {
                let m = self.mw(k);
                m.g = m.pending_g;
            }
            if self.mwr(k).flags_all(WIN_FLAGS_SIZE_STALE) {
                self.win_on_win_size_change(k);
                self.win_update_bounding_shape(k);
                damaged = true;
                self.mw(k).clear_flags(WIN_FLAGS_SIZE_STALE);
            }
            if self.mwr(k).flags_all(WIN_FLAGS_POSITION_STALE) {
                damaged = true;
                self.mw(k).clear_flags(WIN_FLAGS_POSITION_STALE);
            }
            let mons = std::mem::take(&mut self.randr_monitors);
            self.mw(k).update_monitor(&mons);
            self.randr_monitors = mons;
        }
        if self.mwr(k).flags_all(WIN_FLAGS_PROPERTY_STALE) {
            self.win_update_properties(k);
            self.mw(k).clear_flags(WIN_FLAGS_PROPERTY_STALE);
        }
        if self.mwr(k).flags_all(WIN_FLAGS_FACTOR_CHANGED) {
            self.win_on_factor_change(k);
            self.mw(k).clear_flags(WIN_FLAGS_FACTOR_CHANGED);
        }
        if damaged {
            self.add_damage_from_win(k);
        }
    }

    /// `old_win_image = clone_image(win_image, &bounding_shape)` (`win.c:738-741`). The GL
    /// clone shares the texture; the C then re-fetches `win_image` when SIZE_STALE is set,
    /// leaving the clone with the old content. We reproduce that by moving the image: when a
    /// re-fetch is pending the current image *becomes* the old one; otherwise the old image is
    /// the live one (`old_image_is_live`).
    fn snapshot_old_image(&mut self, k: WinKey) {
        let m = self.mw(k);
        if m.win_image.is_none() {
            return;
        }
        if m.flags_all(WIN_FLAGS_SIZE_STALE) {
            m.old_win_image = m.win_image.take();
            m.old_image_is_live = false;
        } else {
            m.old_image_is_live = true;
        }
    }

    // ------------------------------------------------------------------ redirect

    /// `initialize_backend` (`picom.c:437-490`)
    fn initialize_backend(&mut self) -> Result<(), String> {
        let target = if self.overlay != 0 { self.overlay } else { self.x.root };
        let r = Renderer::new(&self.x, target).map_err(|e| e.0)?;
        self.renderer = Some(r);
        for w in self.wins.values_mut() {
            if let Some(m) = &mut w.m {
                m.set_flags(WIN_FLAGS_IMAGES_STALE);
            }
        }
        self.pending_updates = true;
        Ok(())
    }

    /// `destroy_backend` (`picom.c:379-426`)
    fn destroy_backend(&mut self) {
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            if self.renderer.is_some() {
                self.win_release_images(k);
            }
            let _ = self.win_skip_fading(k);
        }
        if let Some(img) = self.root_image.take() {
            self.release_img(img);
        }
        if let Some(r) = self.renderer.take() {
            r.destroy();
        }
    }

    /// `redirect_start` (`picom.c:1244-1300`)
    pub fn redirect_start(&mut self) -> Result<(), String> {
        debug_assert!(!self.redirected);
        if self.overlay != 0 {
            let _ = self.x.conn.map_window(self.overlay);
        }
        self.x
            .conn
            .composite_redirect_subwindows(self.x.root, Redirect::MANUAL)
            .map_err(|e| format!("{e}"))?
            .check()
            .map_err(|_| "Another composite manager is already running (or you are running redirected)".to_string())?;
        self.x_sync();
        if let Err(e) = self.initialize_backend() {
            // Roll the X-side redirection back, so a backend that cannot be created (for
            // example right after a GPU reset) leaves the screen drawing normally without a
            // compositor instead of showing an empty overlay.
            let _ = self.x.conn.composite_unredirect_subwindows(self.x.root, Redirect::MANUAL);
            if self.overlay != 0 {
                let _ = self.x.conn.unmap_window(self.overlay);
            }
            self.x_sync();
            return Err(e);
        }
        let n = 5; // glx_ops.max_buffer_age
        self.damage_ring = (0..n).map(|_| Region::new()).collect();
        self.damage_head = n - 1;
        self.x_sync();
        self.redirected = true;
        self.first_frame = true;
        self.root_damaged();
        self.force_repaint();
        Ok(())
    }

    /// `unredirect` (`picom.c:1302-1327`)
    pub fn unredirect(&mut self) {
        self.destroy_backend();
        let _ = self.x.conn.composite_unredirect_subwindows(self.x.root, Redirect::MANUAL);
        if self.overlay != 0 {
            let _ = self.x.conn.unmap_window(self.overlay);
        }
        self.damage_ring.clear();
        self.x_sync();
        self.redirected = false;
        log::debug!("Screen unredirected.");
    }

    fn x_sync(&self) {
        let _ = self.x.conn.get_input_focus().ok().and_then(|c| c.reply().ok());
    }

    /// `root_damaged` (`picom.c:996-1026`)
    pub fn root_damaged(&mut self) {
        if !self.redirected {
            return;
        }
        if let Some(img) = self.root_image.take() {
            self.release_img(img);
        }
        // x_get_root_back_pixmap: _XROOTPMAP_ID then _XSETROOT_ID
        let mut pixmap = 0;
        for atom in [self.x.atoms._XROOTPMAP_ID, self.x.atoms._XSETROOT_ID] {
            if let Some(p) = props::get_prop_u32s(&self.x, self.x.root, atom, AtomEnum::PIXMAP.into(), 1).first() {
                pixmap = *p;
                break;
            }
        }
        if pixmap != 0 {
            let visual = self.x.screen().root_visual;
            if let Some(r) = self.renderer.as_mut() {
                match r.bind_pixmap(&self.x, &mut self.visuals, pixmap, visual, false) {
                    Ok(img) => self.root_image = Some(img),
                    Err(e) => log::error!("Failed to bind root back pixmap: {}", e.0),
                }
            }
        }
        self.force_repaint();
    }

    /// `configure_root` (`picom.c:494-567`)
    fn configure_root(&mut self) {
        let Some(g) = self.x.conn.get_geometry(self.x.root).ok().and_then(|c| c.reply().ok()) else {
            log::error!("Failed to fetch root geometry");
            return;
        };
        if self.redirected {
            self.destroy_backend();
        }
        self.root_width = g.width as i32;
        self.root_height = g.height as i32;
        self.x.root_width = g.width;
        self.x.root_height = g.height;
        self.screen_reg = Region::rect(0, 0, self.root_width, self.root_height);
        if let Some(top) = self.stack.iter().copied().find(|k| self.wins[*k].managed()) {
            let m = self.mw(top);
            m.reg_ignore = None;
            m.reg_ignore_valid = false;
        }
        if self.redirected {
            for r in &mut self.damage_ring {
                r.clear();
            }
            self.damage_head = self.damage_ring.len() - 1;
            if let Err(e) = self.initialize_backend() {
                log::error!("Failed to reinitialize backend after root change: {e}");
                self.quit = true;
                return;
            }
            self.root_damaged();
            self.force_repaint();
        }
    }

    /// `handle_root_flags` (`picom.c:569-579`)
    fn handle_root_flags(&mut self) {
        if self.root_flags & ROOT_FLAGS_SCREEN_CHANGE != 0 {
            self.update_randr_monitors();
            self.root_flags &= !ROOT_FLAGS_SCREEN_CHANGE;
        }
        if self.root_flags & ROOT_FLAGS_CONFIGURED != 0 {
            self.configure_root();
            self.root_flags &= !ROOT_FLAGS_CONFIGURED;
        }
    }

    /// `handle_pending_updates` (`picom.c:1393-1443`): the critical section
    pub fn handle_pending_updates(&mut self) -> Result<(), String> {
        if !self.pending_updates {
            return Ok(());
        }
        self.grab_server()?;
        self.perf.grabs += 1;
        self.drain_events();
        self.process_damage();
        self.handle_new_windows();
        self.handle_root_flags();
        // refresh_windows
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            if self.wins.contains_key(k) && self.wins[k].managed() {
                self.win_process_update_flags(k);
            }
        }
        // focus recheck (picom.c:1420-1427)
        {
            let focus = self.x.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map(|r| r.focus);
            let need = match self.active_win {
                None => true,
                Some(k) => focus.map(|f| f != self.wins[k].id).unwrap_or(false),
            };
            log::debug!("focus guard: input focus {focus:?}, active_win {:?}, need {need}", self.active_win.map(|k| self.win_name(k)));
            if need {
                self.recheck_focus();
            }
        }
        // refresh_images
        let keys: Vec<WinKey> = self.stack.iter().copied().filter(|k| self.wins[*k].managed()).collect();
        for k in keys {
            self.win_process_image_flags(k);
        }
        self.ungrab_server();
        self.pending_updates = false;
        Ok(())
    }
}

impl Session {
    /// `check_dpms_status` (`picom.c:123-141`): DPMS off forces unredirection.
    pub fn check_dpms(&mut self) {
        use x11rb::protocol::dpms::ConnectionExt as _;
        let Ok(c) = self.x.conn.dpms_info() else { return };
        let Ok(r) = c.reply() else { return };
        let off = r.state && r.power_level != x11rb::protocol::dpms::DPMSMode::ON;
        if off != self.screen_is_off {
            self.screen_is_off = off;
            self.queue_redraw();
        }
    }

    /// Rebuild the GL backend from scratch.
    ///
    /// picom answers SIGUSR1 by tearing the whole session down and re-running
    /// `session_init` (`reset_enable`, `picom.c:1546-1549`, and the `main` loop at
    /// `picom.c:2261-2310`), mostly so it re-reads the config file. There is no config file
    /// here, so the meaningful part is the backend: `unredirect` releases every window
    /// image, the root image and the GL context, and the next `paint_preprocess` redirects
    /// again, which re-creates the context and re-binds every window pixmap.
    pub fn restart_backend(&mut self, why: &str) {
        log::info!("Rebuilding the backend ({why})");
        if self.redirected {
            self.unredirect();
        }
        self.queue_redraw();
    }

    /// `session_destroy`'s unredirect (`picom.c:2092`)
    pub fn unredirect_on_exit(&mut self) {
        if self.redirected {
            self.unredirect();
        }
        // The renderer is dropped by `destroy_backend` above whenever we were redirected;
        // destroy it explicitly for the unredirected case so the GL context goes away
        // before the X connection does.
        if let Some(r) = self.renderer.take() {
            r.destroy();
        }
        let _ = self.x.conn.change_window_attributes(self.x.root, &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT));
        self.x.flush();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EvMode {
    Unknown,
    Frame,
    Client,
}

impl XConn {
    /// Copy of the atom table for borrow-splitting convenience (all `u32`s).
    pub fn atoms_copy(&self) -> crate::x::Atoms {
        crate::x::Atoms { ..self.atoms.clone() }
    }
}

// Rc<Region> helpers used by paint.rs
pub fn rc_region(r: Region) -> Rc<Region> {
    Rc::new(r)
}
