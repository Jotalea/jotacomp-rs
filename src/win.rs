// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/win.c, src/win.h (MIT), src/win_defs.h (no header; repository default).
// Upstream copyright holders and the full derivation table are in NOTICE.

#![allow(dead_code)]
//! The window data model: `struct win` / `struct managed_win` (`src/win.h`), `WSTATE_*`,
//! `WIN_FLAGS_*`, `WMODE_*` (`src/win_defs.h`), plus the pure geometry/region helpers.
//! Session-dependent lifecycle logic lives in `session.rs`.

use crate::region::{Rect, Region};
use crate::render::Image;
use crate::x::atoms::WinType;
use std::collections::HashSet;
use std::rc::Rc;
use x11rb::protocol::damage::Damage;
use x11rb::protocol::xproto::{Atom, MapState, Visualid, Window, WindowClass};

slotmap::new_key_type! { pub struct WinKey; }

/// `winstate_t` (`win_defs.h:55-68`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WinState {
    Unmapping,
    Destroying,
    Mapping,
    Fading,
    Mapped,
    Unmapped,
}

/// `winmode_t` (`win_defs.h:24-28`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WinMode {
    Trans,
    FrameTrans,
    Solid,
}

// `enum win_flags` (`win_defs.h:70-102`)
pub const WIN_FLAGS_PIXMAP_STALE: u32 = 1;
pub const WIN_FLAGS_PIXMAP_NONE: u32 = 2;
pub const WIN_FLAGS_IMAGE_ERROR: u32 = 4;
pub const WIN_FLAGS_SHADOW_STALE: u32 = 8;
pub const WIN_FLAGS_SHADOW_NONE: u32 = 16;
pub const WIN_FLAGS_CLIENT_STALE: u32 = 32;
pub const WIN_FLAGS_MAPPED: u32 = 64;
pub const WIN_FLAGS_PROPERTY_STALE: u32 = 128;
pub const WIN_FLAGS_SIZE_STALE: u32 = 256;
pub const WIN_FLAGS_POSITION_STALE: u32 = 512;
pub const WIN_FLAGS_FACTOR_CHANGED: u32 = 1024;
pub const WIN_FLAGS_IMAGES_STALE: u32 = WIN_FLAGS_PIXMAP_STALE | WIN_FLAGS_SHADOW_STALE;
pub const WIN_FLAGS_IMAGES_NONE: u32 = WIN_FLAGS_PIXMAP_NONE | WIN_FLAGS_SHADOW_NONE;

// dwm_mask (`win.h:104-108`) and animation_is_tag (`win.h:109-113`)
pub const ANIM_PREV_TAG: u32 = 1;
pub const ANIM_NEXT_TAG: u32 = 1 << 1;
pub const ANIM_UNMAP: u32 = 1 << 2;
pub const ANIM_SPECIAL_MINIMIZE: u32 = 1 << 3;
pub const ANIM_IN_TAG: u16 = 1;
pub const ANIM_SLOW: u16 = 1 << 1;
pub const ANIM_FAST: u16 = 1 << 2;
pub const ANIM_FADE: u16 = 1 << 3;

/// `struct win_geometry` (`win.h:95-101`): x/y of the outer top-left, size without border.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Geometry {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub border_width: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Margin {
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
}

/// The parts of `xcb_get_window_attributes_reply_t` the C reads (`w->a`).
#[derive(Clone, Copy, Debug)]
pub struct Attrs {
    pub map_state: MapState,
    pub override_redirect: bool,
    pub visual: Visualid,
    pub class: WindowClass,
}

/// `struct managed_win` (`win.h:116-301`), restricted to the fields this configuration uses.
pub struct ManagedWin {
    pub a: Attrs,
    /// current, possibly animation-interpolated geometry (what we draw)
    pub g: Geometry,
    /// X's truth; the animation destination
    pub pending_g: Geometry,
    pub widthb: i32,
    pub heightb: i32,
    pub randr_monitor: i32,
    pub frame_has_alpha: bool,
    pub client_has_alpha: bool,
    pub stacking_rank: i32,
    pub prev_trans: Option<WinKey>,

    pub state: WinState,
    pub mode: WinMode,
    pub to_paint: bool,
    pub in_openclose: bool,
    pub bounding_shaped: bool,
    pub rounded_corners: bool,
    pub unredir_if_possible_excluded: bool,
    pub dwm_mask: u32,
    pub animation_is_tag: u16,

    pub client_win: Window,
    pub window_type: WinType,
    pub wmwin: bool,
    pub leader: Window,
    pub cache_leader: Window,
    pub name: Option<String>,
    pub class_instance: Option<String>,
    pub class_general: Option<String>,
    pub role: Option<String>,
    pub frame_extents: Margin,
    pub stale_props: HashSet<Atom>,
    /// cached `_NET_WM_STATE` contains FULLSCREEN (deviation 9 in NOTES.md)
    pub fullscreen: bool,
    /// cached `_NET_WM_BYPASS_COMPOSITOR == 1`
    pub bypass_compositor: bool,
    /// `_GTK_FRAME_EXTENTS` exists on the client with type CARDINAL (`None`: no client);
    /// the `_GTK_FRAME_EXTENTS@:c` rule leaf. Cached with the two above (deviation: the C
    /// fetches all three on every `win_on_factor_change`, i.e. on every move/resize).
    pub gtk_frame_extents_cardinal: Option<bool>,
    /// the three cached properties need re-reading (`refresh_state_props`)
    pub state_props_stale: bool,
    /// in `Session::damaged_wins`, waiting for `process_damage`
    pub damage_pending: bool,

    pub opacity: f64,
    pub opacity_target: f64,
    pub opacity_target_old: f64,
    pub has_opacity_prop: bool,
    pub opacity_prop: u32,
    pub opacity_is_set: bool,
    pub opacity_set: f64,
    pub focused: bool,
    pub fade_excluded: bool,

    pub animation_center_x: f64,
    pub animation_center_y: f64,
    pub animation_dest_center_x: f64,
    pub animation_dest_center_y: f64,
    pub animation_w: f64,
    pub animation_h: f64,
    pub animation_dest_w: f64,
    pub animation_dest_h: f64,
    pub animation_velocity_x: f64,
    pub animation_velocity_y: f64,
    pub animation_velocity_w: f64,
    pub animation_velocity_h: f64,
    pub animation_progress: f64,
    pub animation_inv_og_distance: f64,

    pub win_image: Option<Image>,
    pub old_win_image: Option<Image>,
    /// C: `old_win_image` is a refcounted clone sharing `win_image`'s texture; when the
    /// pixmap is not about to be re-fetched the "old" image is simply the live one.
    pub old_image_is_live: bool,
    pub mask_image: Option<Image>,
    /// cached blur result (`render::blur::BlurTarget`); released with the mask
    pub blur_target: Option<crate::render::blur::BlurTarget>,
    pub damage: Damage,
    pub ever_damaged: bool,
    pub pixmap_damaged: bool,
    pub bounding_shape: Region,
    pub flags: u32,
    pub reg_ignore: Option<Rc<Region>>,
    pub reg_ignore_valid: bool,
    pub corner_radius: i32,
    pub blur_background: bool,
}

/// `struct win` (`win.h:80-93`)
pub struct Win {
    pub id: Window,
    pub is_new: bool,
    pub destroyed: bool,
    pub m: Option<ManagedWin>,
}

impl Win {
    pub fn managed(&self) -> bool {
        self.m.is_some()
    }
}

impl ManagedWin {
    /// `win_def` template in `fill_win` (`win.c:1647-1731`)
    pub fn new(a: Attrs, pending_g: Geometry, damage: Damage, frame_has_alpha: bool) -> ManagedWin {
        ManagedWin {
            a,
            g: Geometry::default(),
            pending_g,
            widthb: 0,
            heightb: 0,
            randr_monitor: -1,
            frame_has_alpha,
            client_has_alpha: false,
            stacking_rank: 0,
            prev_trans: None,
            state: WinState::Unmapped,
            mode: WinMode::Trans,
            to_paint: false,
            in_openclose: true,
            bounding_shaped: false,
            rounded_corners: false,
            unredir_if_possible_excluded: false,
            dwm_mask: 0,
            animation_is_tag: 0,
            client_win: 0,
            window_type: WinType::Unknown,
            wmwin: false,
            leader: 0,
            cache_leader: 0,
            name: None,
            class_instance: None,
            class_general: None,
            role: None,
            frame_extents: Margin::default(),
            stale_props: HashSet::new(),
            fullscreen: false,
            bypass_compositor: false,
            gtk_frame_extents_cardinal: None,
            state_props_stale: true,
            damage_pending: false,
            opacity: 0.0,
            opacity_target: 0.0,
            opacity_target_old: 0.0,
            has_opacity_prop: false,
            opacity_prop: 0xffff_ffff,
            opacity_is_set: false,
            opacity_set: 1.0,
            focused: false,
            fade_excluded: false,
            animation_center_x: 0.0,
            animation_center_y: 0.0,
            animation_dest_center_x: 0.0,
            animation_dest_center_y: 0.0,
            animation_w: 0.0,
            animation_h: 0.0,
            animation_dest_w: 0.0,
            animation_dest_h: 0.0,
            animation_velocity_x: 0.0,
            animation_velocity_y: 0.0,
            animation_velocity_w: 0.0,
            animation_velocity_h: 0.0,
            // commit 893a4e8: 1.0 = "not animating"
            animation_progress: 1.0,
            animation_inv_og_distance: f64::NAN,
            win_image: None,
            old_win_image: None,
            old_image_is_live: false,
            mask_image: None,
            blur_target: None,
            damage,
            ever_damaged: false,
            pixmap_damaged: false,
            bounding_shape: Region::new(),
            flags: WIN_FLAGS_IMAGES_NONE,
            reg_ignore: None,
            reg_ignore_valid: false,
            corner_radius: 0,
            blur_background: false,
        }
    }

    // --- flags (`win.c:2853-2937`). On a DESTROYING window both are no-ops.
    pub fn set_flags(&mut self, f: u32) {
        if self.state == WinState::Destroying {
            if self.animation_progress == 1.0 {
                log::error!("Flags set on a destroyed window {:?}", self.name);
            }
            return;
        }
        self.flags |= f;
    }
    pub fn clear_flags(&mut self, f: u32) {
        if self.state == WinState::Destroying {
            if self.animation_progress == 1.0 {
                log::warn!("Flags cleared on a destroyed window {:?}", self.name);
            }
            return;
        }
        self.flags &= !f;
    }
    pub fn flags_any(&self, f: u32) -> bool {
        self.flags & f != 0
    }
    pub fn flags_all(&self, f: u32) -> bool {
        self.flags & f == f
    }
    pub fn set_properties_stale(&mut self, props: &[Atom]) {
        for p in props {
            self.stale_props.insert(*p);
        }
        self.set_flags(WIN_FLAGS_PROPERTY_STALE);
    }
    pub fn fetch_and_unset_property_stale(&mut self, p: Atom) -> bool {
        self.stale_props.remove(&p)
    }

    /// `win_is_real_visible` (`win.c:125`)
    pub fn is_real_visible(&self) -> bool {
        !matches!(self.state, WinState::Unmapped | WinState::Destroying | WinState::Unmapping)
    }
    /// `win_is_mapped_in_x` (`win.c:2987`): note DESTROYING counts, UNMAPPING does not.
    pub fn is_mapped_in_x(&self) -> bool {
        matches!(self.state, WinState::Mapping | WinState::Fading | WinState::Mapped | WinState::Destroying)
            || self.flags & WIN_FLAGS_MAPPED != 0
    }
    /// `win_has_alpha` / `win_client_has_alpha` (`win.c:989-997`)
    pub fn has_alpha(&self) -> bool {
        self.frame_has_alpha
    }
    /// `win_has_frame` (`win.h:540`): any non-zero frame extent
    pub fn has_frame(&self) -> bool {
        let f = &self.frame_extents;
        f.top != 0 || f.left != 0 || f.right != 0 || f.bottom != 0
    }
    /// `win_calc_frame_extents` (`win.h:528-535`): extents max'd with the border width
    pub fn calc_frame_extents(&self) -> Margin {
        let b = self.g.border_width as i32;
        Margin {
            top: self.frame_extents.top.max(b),
            left: self.frame_extents.left.max(b),
            bottom: self.frame_extents.bottom.max(b),
            right: self.frame_extents.right.max(b),
        }
    }

    /// `win_calc_mode` (`win.c:999-1027`)
    pub fn calc_mode(&self) -> WinMode {
        if self.opacity < 1.0 {
            return WinMode::Trans;
        }
        if self.has_alpha() {
            if self.client_win == 0 {
                return WinMode::Trans;
            }
            if self.client_has_alpha {
                return WinMode::Trans;
            }
            if self.has_frame() {
                return WinMode::FrameTrans;
            }
        }
        WinMode::Solid
    }

    // --- regions (`win.c:224-283`, `win.h:488-522`, `win.c:2030-2040`)
    /// `win_get_region_local`: full `widthb × heightb` rect at origin
    pub fn region_local(&self) -> Region {
        Region::rect(0, 0, self.widthb, self.heightb)
    }
    /// `win_get_region_noframe_local`
    pub fn region_noframe_local(&self) -> Region {
        let m = self.calc_frame_extents();
        let x = m.left;
        let y = m.top;
        let w = self.widthb - m.left - m.right;
        let h = self.heightb - m.top - m.bottom;
        if w > 0 && h > 0 {
            Region::rect(x, y, w, h)
        } else {
            Region::new()
        }
    }
    /// `win_get_region_frame_local`: the four frame bands ∩ window rect
    pub fn region_frame_local(&self) -> Region {
        let m = self.calc_frame_extents();
        let mut r = Region::new();
        let (wb, hb) = (self.widthb, self.heightb);
        r.union_rect(Rect::new(0, 0, wb, m.top));
        r.union_rect(Rect::new(0, hb - m.bottom, wb, m.bottom));
        r.union_rect(Rect::new(0, 0, m.left, hb));
        r.union_rect(Rect::new(wb - m.right, 0, m.right, hb));
        r.intersect(&self.region_local())
    }
    /// `win_region_remove_corners` (`win.h:488-504`): subtract the four radius×radius squares
    pub fn region_remove_corners(&self, r: &Region) -> Region {
        if self.corner_radius == 0 {
            return r.clone();
        }
        let c = self.corner_radius;
        let (wb, hb) = (self.widthb, self.heightb);
        let mut corners = Region::new();
        corners.union_rect(Rect::new(0, 0, c, c));
        corners.union_rect(Rect::new(wb - c, 0, c, c));
        corners.union_rect(Rect::new(0, hb - c, c, c));
        corners.union_rect(Rect::new(wb - c, hb - c, c, c));
        r.subtract(&corners)
    }
    pub fn region_noframe_local_without_corners(&self) -> Region {
        self.region_remove_corners(&self.region_noframe_local())
    }
    /// `win_get_bounding_shape_global_by_val`
    pub fn bounding_shape_global(&self) -> Region {
        self.bounding_shape.translated(self.g.x as i32, self.g.y as i32)
    }
    /// `win_get_bounding_shape_global_without_corners_by_val`
    pub fn bounding_shape_global_without_corners(&self) -> Region {
        self.region_remove_corners(&self.bounding_shape).translated(self.g.x as i32, self.g.y as i32)
    }
    /// `win_extents` (shadow off → just the border-inclusive rect), global coords
    pub fn extents(&self) -> Region {
        Region::rect(self.g.x as i32, self.g.y as i32, self.widthb, self.heightb)
    }
    /// `win_update_monitor` (`win.c:2588-2605`): X-axis containment only (commit 44cfa0b)
    pub fn update_monitor(&mut self, mons: &[Rect]) {
        for (i, e) in mons.iter().enumerate() {
            if e.x1 <= self.g.x as i32 && e.x2 >= self.g.x as i32 + self.widthb {
                self.randr_monitor = i as i32;
                return;
            }
        }
        self.randr_monitor = -1;
    }
}
