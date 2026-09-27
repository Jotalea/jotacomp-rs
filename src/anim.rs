// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/win.c init_animation and the fork animation code (MIT header).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! `init_animation` (`win.c:477-633`) and the spring step (`picom.c:616-779`).
//! Only the branches reachable with this configuration are ported: `zoom` for open, unmap
//! and transient; `none` for the degenerate ANIM_NEXT_TAG path (`animation-for-next-tag`
//! defaults to none). See NOTES.md and notes/notes_animation.md.

use crate::config::{self, OpenWindowAnimation as A};
use crate::session::Session;
use crate::win::*;
use crate::x::atoms::WinType;
use crate::x::props;

impl Session {
    /// `is_transient` (`win.c:180-186`): every non-NORMAL type, or a NORMAL window whose
    /// client has WM_TRANSIENT_FOR.
    fn is_transient(&self, k: WinKey) -> bool {
        let m = self.mwr(k);
        m.window_type != WinType::Normal
            || (m.window_type != WinType::Tooltip && props::has_prop(&self.x, m.client_win, self.x.atoms.WM_TRANSIENT_FOR))
    }

    /// `init_animation`
    pub fn init_animation(&mut self, k: WinKey) {
        self.mw(k).animation_is_tag = 0;
        // monitor centre (only used by animations this config does not select; computed for
        // parity of `randr_monitor` side effects)
        if self.mwr(k).randr_monitor == -1 {
            let mons = std::mem::take(&mut self.randr_monitors);
            self.mw(k).update_monitor(&mons);
            self.randr_monitors = mons;
        }
        let mut animation = config::ANIMATION_FOR_OPEN_WINDOW;
        let transient = self.is_transient(k);
        let dwm_mask = self.mwr(k).dwm_mask;
        if transient {
            animation = config::ANIMATION_FOR_TRANSIENT_WINDOW;
        } else if dwm_mask & ANIM_NEXT_TAG != 0 {
            animation = config::ANIMATION_FOR_NEXT_TAG;
            let tag = if animation as u8 >= A::Zoom as u8 { ANIM_FAST } else { ANIM_SLOW };
            self.mw(k).animation_is_tag |= tag;
            if config::ENABLE_FADING_NEXT_TAG {
                let m = self.mw(k);
                m.opacity = 0.0;
                m.state = WinState::Fading;
            }
        } else if dwm_mask & ANIM_UNMAP != 0 {
            animation = config::ANIMATION_FOR_UNMAP_WINDOW;
        }
        let to_dest = dwm_mask & ANIM_UNMAP != 0;
        let m = self.mw(k);
        let pg = m.pending_g;
        // `anim_x/y/w/h` point at the current fields, or at the dest fields when ANIM_UNMAP
        let set = |m: &mut ManagedWin, cx: f64, cy: f64, w: f64, h: f64| {
            if to_dest {
                m.animation_dest_center_x = cx;
                m.animation_dest_center_y = cy;
                m.animation_dest_w = w;
                m.animation_dest_h = h;
            } else {
                m.animation_center_x = cx;
                m.animation_center_y = cy;
                m.animation_w = w;
                m.animation_h = h;
            }
        };
        match animation {
            A::None => {
                // writes the current fields regardless of the redirect (`win.c:526-531`)
                m.animation_center_x = pg.x as f64 + pg.width as f64 * 0.5;
                m.animation_center_y = pg.y as f64 + pg.height as f64 * 0.5;
                m.animation_w = pg.width as f64;
                m.animation_h = pg.height as f64;
            }
            A::Zoom => {
                set(m, pg.x as f64 + pg.width as f64 * 0.5, pg.y as f64 + pg.height as f64 * 0.5, 0.0, 0.0);
            }
            other => {
                // not selectable by this configuration
                log::error!("animation {other:?} is not ported");
                set(m, pg.x as f64 + pg.width as f64 * 0.5, pg.y as f64 + pg.height as f64 * 0.5, 0.0, 0.0);
            }
        }
    }
}
