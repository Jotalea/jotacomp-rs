// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/atom.h (no header; repository default), src/common.h WINTYPES (MIT).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! Atoms interned at startup. The list mirrors `src/atom.h` ATOM_LIST1/ATOM_LIST2; the
//! window-type table mirrors `WINTYPES[]` in `src/common.h` and `enum wintype` in
//! `src/win_defs.h` (same order, so the indices match the C).

use x11rb::protocol::xproto::{Atom, ConnectionExt};
use x11rb::xcb_ffi::XCBConnection;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum WinType {
    Unknown = 0,
    Desktop,
    Dock,
    Toolbar,
    Menu,
    Utility,
    Splash,
    Dialog,
    Normal,
    DropdownMenu,
    PopupMenu,
    Tooltip,
    Notification,
    Combo,
    Dnd,
}

pub const NUM_WINTYPES: usize = 15;

/// `WINTYPES[]` (`src/common.h`): the strings `window_type = '...'` rules match against.
pub const WINTYPE_NAMES: [&str; NUM_WINTYPES] = [
    "unknown",
    "desktop",
    "dock",
    "toolbar",
    "menu",
    "utility",
    "splash",
    "dialog",
    "normal",
    "dropdown_menu",
    "popup_menu",
    "tooltip",
    "notification",
    "combo",
    "dnd",
];

#[allow(dead_code)]
impl WinType {
    pub fn from_index(i: usize) -> WinType {
        // SAFETY-free: bounded table lookup
        const ALL: [WinType; NUM_WINTYPES] = [
            WinType::Unknown,
            WinType::Desktop,
            WinType::Dock,
            WinType::Toolbar,
            WinType::Menu,
            WinType::Utility,
            WinType::Splash,
            WinType::Dialog,
            WinType::Normal,
            WinType::DropdownMenu,
            WinType::PopupMenu,
            WinType::Tooltip,
            WinType::Notification,
            WinType::Combo,
            WinType::Dnd,
        ];
        ALL[i]
    }
    pub fn name(self) -> &'static str {
        WINTYPE_NAMES[self as usize]
    }
}

macro_rules! atoms {
    ($($name:ident),* $(,)?) => {
        #[allow(non_snake_case, dead_code)]
        #[derive(Clone)]
        pub struct Atoms {
            $(pub $name: Atom,)*
            /// `_NET_WM_WINDOW_TYPE_*` in `WinType` order; index 0 (unknown) is NONE.
            pub wintypes: [Atom; NUM_WINTYPES],
            /// `_NET_WM_CM_S<screen>`, the compositor selection for the screen we manage
            /// (`register_cm`, `picom.c:1151-1174`, which builds the name the same way).
            pub cm_selection: Atom,
        }
        impl Atoms {
            #[allow(non_snake_case, clippy::too_many_lines)]
            pub fn intern(conn: &XCBConnection, screen: usize) -> Result<Atoms, x11rb::errors::ReplyError> {
                $(let $name = conn.intern_atom(false, stringify!($name).as_bytes())?;)*
                let mut wt = Vec::with_capacity(NUM_WINTYPES);
                for i in 1..NUM_WINTYPES {
                    let s = format!("_NET_WM_WINDOW_TYPE_{}", WINTYPE_NAMES[i].to_ascii_uppercase());
                    wt.push(conn.intern_atom(false, s.as_bytes())?);
                }
                let cm = conn.intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?;
                let mut wintypes = [0u32; NUM_WINTYPES];
                for (i, c) in wt.into_iter().enumerate() {
                    wintypes[i + 1] = c.reply()?.atom;
                }
                Ok(Atoms {
                    $($name: $name.reply()?.atom,)*
                    wintypes,
                    cm_selection: cm.reply()?.atom,
                })
            }
        }
    };
}

atoms! {
    _NET_WM_WINDOW_OPACITY,
    _NET_FRAME_EXTENTS,
    WM_STATE,
    _NET_WM_NAME,
    _NET_WM_PID,
    WM_NAME,
    WM_CLASS,
    WM_ICON_NAME,
    WM_TRANSIENT_FOR,
    WM_WINDOW_ROLE,
    WM_CLIENT_LEADER,
    WM_CLIENT_MACHINE,
    _NET_ACTIVE_WINDOW,
    _COMPTON_SHADOW,
    _NET_WM_WINDOW_TYPE,
    _NET_WM_STATE,
    _NET_WM_STATE_FULLSCREEN,
    _NET_WM_STATE_HIDDEN,
    _NET_WM_BYPASS_COMPOSITOR,
    UTF8_STRING,
    C_STRING,
    _GTK_FRAME_EXTENTS,
    _XROOTPMAP_ID,
    ESETROOT_PMAP_ID,
    _XSETROOT_ID,
    WM_PROTOCOLS,
}
