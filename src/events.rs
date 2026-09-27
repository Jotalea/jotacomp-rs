// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/event.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! X event handling: a port of `src/event.c` for the events this configuration selects.

use crate::region::{Rect, Region};
use crate::session::{EvMode, Session, ROOT_FLAGS_CONFIGURED, ROOT_FLAGS_SCREEN_CHANGE};
use crate::win::*;
use crate::x::props;
use x11rb::connection::Connection;
use x11rb::protocol::damage::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{self, ConnectionExt as _, EventMask, MapState, Place};
use x11rb::protocol::Event;

impl Session {
    /// `handle_queued_x_events`: drain everything already queued.
    pub fn drain_events(&mut self) {
        while let Ok(Some(ev)) = self.x.conn.poll_for_event() {
            self.ev_handle(ev);
        }
    }

    /// `ev_handle` (`event.c:668-753`)
    pub fn ev_handle(&mut self, ev: Event) {
        self.queue_redraw();
        if !matches!(ev, Event::DamageNotify(_)) {
            log::trace!("event {ev:?}");
        }
        match ev {
            Event::Error(e) => log::debug!("X error: {e:?}"),
            Event::CreateNotify(e) => {
                if e.parent == self.x.root && e.window != self.overlay {
                    self.add_win_top(e.window);
                }
            }
            Event::ConfigureNotify(e) => {
                if e.window == self.x.root {
                    self.root_flags |= ROOT_FLAGS_CONFIGURED;
                    self.pending_updates = true;
                } else {
                    self.configure_win(&e);
                }
            }
            Event::DestroyNotify(e) => self.ev_destroy_notify(e.window),
            Event::MapNotify(e) => self.ev_map_notify(e.window),
            Event::UnmapNotify(e) => {
                if let Some(k) = self.find_managed_win(e.window) {
                    self.unmap_win_start(k);
                }
            }
            Event::ReparentNotify(e) => self.ev_reparent_notify(e.window, e.parent),
            Event::CirculateNotify(e) => {
                if let Some(k) = self.find_win(e.window) {
                    if e.place == Place::ON_TOP {
                        self.restack_top(k);
                    } else {
                        self.restack_bottom(k);
                    }
                }
            }
            Event::Expose(e) => {
                if e.window == self.x.root || (self.overlay != 0 && e.window == self.overlay) {
                    self.expose_rects.push(Rect::new(e.x as i32, e.y as i32, e.width as i32, e.height as i32));
                    if e.count == 0 {
                        let reg = Region::from_rects(&self.expose_rects);
                        self.expose_rects.clear();
                        self.add_damage(&reg);
                    }
                }
            }
            Event::PropertyNotify(e) => self.ev_property_notify(e.window, e.atom),
            Event::SelectionClear(_) => {
                log::error!("Another composite manager started and took the _NET_WM_CM_Sn selection.");
                self.quit = true;
            }
            Event::DamageNotify(e) => {
                if let Some(k) = self.find_managed_win(e.drawable) {
                    self.repair_win(k);
                }
            }
            Event::ShapeNotify(e) => self.ev_shape_notify(e.affected_window),
            Event::RandrScreenChangeNotify(_) => {
                self.root_flags |= ROOT_FLAGS_SCREEN_CHANGE;
                self.pending_updates = true;
            }
            _ => {}
        }
    }

    /// `configure_win` (`event.c:192-247`)
    fn configure_win(&mut self, ce: &xproto::ConfigureNotifyEvent) {
        let Some(k) = self.find_win(ce.window) else { return };
        self.restack_above(k, ce.above_sibling);
        if !self.wins[k].managed() {
            return;
        }
        let m = self.mw(k);
        let position_changed = m.pending_g.x != ce.x || m.pending_g.y != ce.y;
        let size_changed = m.pending_g.width != ce.width || m.pending_g.height != ce.height || m.pending_g.border_width != ce.border_width;
        if position_changed || size_changed {
            m.set_flags(WIN_FLAGS_FACTOR_CHANGED);
            if position_changed {
                m.pending_g.x = ce.x;
                m.pending_g.y = ce.y;
                m.set_flags(WIN_FLAGS_POSITION_STALE);
            }
            if size_changed {
                m.pending_g.width = ce.width;
                m.pending_g.height = ce.height;
                m.pending_g.border_width = ce.border_width;
                m.set_flags(WIN_FLAGS_SIZE_STALE);
            }
            self.pending_updates = true;
            let mons = std::mem::take(&mut self.randr_monitors);
            self.mw(k).update_monitor(&mons);
            self.randr_monitors = mons;
        }
        self.mw(k).a.override_redirect = ce.override_redirect;
    }

    /// `ev_destroy_notify` (`event.c:259-279`)
    fn ev_destroy_notify(&mut self, window: xproto::Window) {
        let w = self.find_win(window);
        let mut mw = self.find_toplevel(window);
        if let Some(t) = mw {
            if self.mwr(t).client_win == self.wins[t].id {
                mw = None;
            }
        }
        if let Some(k) = w {
            let _ = self.destroy_win_start(k);
        } else if let Some(t) = mw {
            self.win_unmark_client(t);
            self.mw(t).set_flags(WIN_FLAGS_CLIENT_STALE);
            self.pending_updates = true;
        } else {
            log::debug!("Received a destroy notify from an unknown window, {window:#x}");
        }
    }

    /// `ev_map_notify` (`event.c:281-306`)
    fn ev_map_notify(&mut self, window: xproto::Window) {
        if self.overlay != 0 && window == self.overlay && !self.redirected {
            log::debug!("Overlay is mapped while we are not redirected");
            let _ = self.x.conn.unmap_window(self.overlay);
            return;
        }
        let Some(k) = self.find_managed_win(window) else { return };
        self.mw(k).set_flags(WIN_FLAGS_MAPPED);
        self.pending_updates = true;
    }

    /// `ev_reparent_notify` (`event.c:315-389`)
    fn ev_reparent_notify(&mut self, window: xproto::Window, parent: xproto::Window) {
        if let Some(t) = self.find_toplevel(window) {
            self.win_unmark_client(t);
            self.mw(t).set_flags(WIN_FLAGS_CLIENT_STALE);
            self.pending_updates = true;
        }
        if parent == self.x.root {
            match self.find_win(window) {
                Some(k) => self.restack_top(k),
                None => {
                    self.add_win_top(window);
                }
            }
        } else {
            if let Some(k) = self.find_win(window) {
                let freed = self.destroy_win_start(k);
                if !freed && self.wins.contains_key(k) && self.wins[k].managed() {
                    let _ = self.win_skip_fading(k);
                }
            }
            let mask = self.determine_evmask(window, EvMode::Unknown);
            let _ = self.x.conn.change_window_attributes(window, &xproto::ChangeWindowAttributesAux::new().event_mask(mask));
            if !props::has_prop(&self.x, window, self.x.atoms.WM_STATE) {
                let _ = self.x.conn.change_window_attributes(
                    window,
                    &xproto::ChangeWindowAttributesAux::new().event_mask(mask | EventMask::PROPERTY_CHANGE),
                );
            } else if let Some(top) = self.find_managed_window_or_parent(parent) {
                let st = self.mwr(top).state;
                if st != WinState::Unmapped && st != WinState::Unmapping {
                    self.mw(top).set_flags(WIN_FLAGS_CLIENT_STALE);
                    self.pending_updates = true;
                } else {
                    self.win_unmark_client(top);
                }
            } else {
                log::debug!("parent {parent:#x} not found");
            }
        }
    }

    /// `ev_property_notify` (`event.c:438-578`)
    fn ev_property_notify(&mut self, window: xproto::Window, atom: xproto::Atom) {
        let at = self.x.atoms_copy();
        if window == self.x.root {
            if atom == at._NET_ACTIVE_WINDOW {
                self.pending_updates = true;
            } else if atom == at._XROOTPMAP_ID || atom == at._XSETROOT_ID {
                self.root_damaged();
            }
            return;
        }
        self.pending_updates = true;
        if atom == at.WM_STATE {
            if self.find_toplevel(window).is_none() {
                let mask = self.determine_evmask(window, EvMode::Unknown);
                let _ = self.x.conn.change_window_attributes(window, &xproto::ChangeWindowAttributesAux::new().event_mask(mask));
                if let Some(top) = self.find_managed_window_or_parent(window) {
                    self.mw(top).set_flags(WIN_FLAGS_CLIENT_STALE);
                }
            }
            return;
        }
        if atom == at._NET_WM_WINDOW_TYPE {
            if let Some(k) = self.find_toplevel(window) {
                self.mw(k).set_properties_stale(&[atom]);
            }
        }
        if atom == at._NET_WM_BYPASS_COMPOSITOR {
            // C re-reads it at paint time; we refresh the cache now (NOTES.md deviation 9)
            if let Some(k) = self.find_toplevel(window).or_else(|| self.find_managed_win(window)) {
                self.refresh_state_props(k);
            }
            self.queue_redraw();
        }
        if atom == at._NET_WM_WINDOW_OPACITY {
            if let Some(k) = self.find_managed_win(window).or_else(|| self.find_toplevel(window)) {
                self.mw(k).set_properties_stale(&[atom]);
            }
        }
        if atom == at._NET_FRAME_EXTENTS || atom == at.WM_NAME || atom == at._NET_WM_NAME || atom == at.WM_CLASS || atom == at.WM_WINDOW_ROLE {
            if let Some(k) = self.find_toplevel(window) {
                self.mw(k).set_properties_stale(&[atom]);
            }
        }
        if atom == at._COMPTON_SHADOW {
            if let Some(k) = self.find_managed_win(window) {
                self.mw(k).set_properties_stale(&[atom]);
            }
        }
        if (crate::config::DETECT_TRANSIENT && atom == at.WM_TRANSIENT_FOR) || (crate::config::DETECT_CLIENT_LEADER && atom == at.WM_CLIENT_LEADER) {
            if let Some(k) = self.find_toplevel(window) {
                self.mw(k).set_properties_stale(&[atom]);
            }
        }
        if self.tracked_atoms.contains(&atom) {
            if let Some(k) = self.find_managed_win(window).or_else(|| self.find_toplevel(window)) {
                self.mw(k).set_flags(WIN_FLAGS_FACTOR_CHANGED);
            }
        }
    }

    /// `repair_win` (`event.c:580-617`)
    fn repair_win(&mut self, k: WinKey) {
        let dmg = self.mwr(k).damage;
        let parts;
        if !self.mwr(k).ever_damaged {
            parts = self.mwr(k).extents();
            let _ = self.x.conn.damage_subtract(dmg, x11rb::NONE, x11rb::NONE);
        } else {
            let _ = self.x.conn.damage_subtract(dmg, x11rb::NONE, self.damaged_region);
            let mut p = Region::new();
            if let Some(r) = self.x.conn.xfixes_fetch_region(self.damaged_region).ok().and_then(|c| c.reply().ok()) {
                for xr in r.rectangles {
                    p.union_rect(Rect::new(xr.x as i32, xr.y as i32, xr.width as i32, xr.height as i32));
                }
            }
            let m = self.mwr(k);
            p.translate(m.g.x as i32 + m.g.border_width as i32, m.g.y as i32 + m.g.border_width as i32);
            parts = p;
        }
        let m = self.mw(k);
        m.ever_damaged = true;
        m.pixmap_damaged = true;
        if !self.redirected {
            return;
        }
        let mut parts = parts;
        if let Some(ri) = &self.mwr(k).reg_ignore {
            if self.win_is_region_ignore_valid(k) {
                parts = parts.subtract(ri);
            }
        }
        self.add_damage(&parts);
    }

    /// `win_is_region_ignore_valid` (`win.c:2183-2193`): false if any window above is invalid
    fn win_is_region_ignore_valid(&self, k: WinKey) -> bool {
        for x in &self.stack {
            if *x == k {
                break;
            }
            if let Some(m) = &self.wins[*x].m {
                if !m.reg_ignore_valid {
                    return false;
                }
            }
        }
        true
    }

    /// `ev_shape_notify` (`event.c:635-657`)
    fn ev_shape_notify(&mut self, window: xproto::Window) {
        let Some(k) = self.find_managed_win(window) else { return };
        if self.mwr(k).a.map_state == MapState::UNMAPPED {
            return;
        }
        if !self.mwr(k).flags_any(WIN_FLAGS_SIZE_STALE | WIN_FLAGS_POSITION_STALE) {
            let tmp = self.mwr(k).bounding_shape_global();
            self.add_damage(&tmp);
        }
        let m = self.mw(k);
        m.reg_ignore_valid = false;
        m.set_flags(WIN_FLAGS_SIZE_STALE);
        self.pending_updates = true;
    }
}
