// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/x.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

#![allow(dead_code)]
//! Property fetch helpers, mirroring `x_get_prop`/`wid_get_prop_*` in `src/x.c`/`src/win.c`.

use super::XConn;
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, Window};

/// Raw property fetch: `xcb_get_property(delete=0, w, atom, rtype, 0, length)`; returns
/// `None` on error, on wrong type (when `rtype` is not ANY), or on wrong format.
pub fn get_prop(
    x: &XConn,
    w: Window,
    atom: Atom,
    rtype: Atom,
    format: u8,
    length: u32,
) -> Option<xproto::GetPropertyReply> {
    let r = x.conn.get_property(false, w, atom, rtype, 0, length).ok()?.reply().ok()?;
    if r.type_ == 0 || (rtype != AtomEnum::ANY.into() && r.type_ != rtype) || r.format != format {
        return None;
    }
    Some(r)
}

pub fn get_prop_u32s(x: &XConn, w: Window, atom: Atom, rtype: Atom, length: u32) -> Vec<u32> {
    match get_prop(x, w, atom, rtype, 32, length) {
        Some(r) => r.value32().map(|it| it.collect()).unwrap_or_default(),
        None => Vec::new(),
    }
}

/// `wid_has_prop` (`src/x.c`): property exists with any type/format.
pub fn has_prop(x: &XConn, w: Window, atom: Atom) -> bool {
    match x.conn.get_property(false, w, atom, AtomEnum::ANY, 0, 0) {
        Ok(c) => match c.reply() {
            Ok(r) => r.type_ != 0,
            Err(_) => false,
        },
        Err(_) => false,
    }
}

/// `wid_get_text_prop` (`src/x.c`): returns the strings of a text property
/// (STRING / UTF8_STRING / C_STRING, format 8), split on NUL.
pub fn get_text_prop(x: &XConn, w: Window, atom: Atom) -> Option<Vec<String>> {
    let r = x
        .conn
        .get_property(false, w, atom, AtomEnum::ANY, 0, u32::MAX / 4)
        .ok()?
        .reply()
        .ok()?;
    if r.type_ == 0 || r.format != 8 {
        return None;
    }
    let string_atom: Atom = AtomEnum::STRING.into();
    if r.type_ != string_atom && r.type_ != x.atoms.UTF8_STRING && r.type_ != x.atoms.C_STRING {
        return None;
    }
    let mut out: Vec<String> = r
        .value
        .split(|b| *b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    // A trailing NUL yields an empty last element; XGetTextProperty/Xutf8TextPropertyToTextList
    // would not report it.
    if out.len() > 1 && out.last().map(|s| s.is_empty()).unwrap_or(false) {
        out.pop();
    }
    Some(out)
}

pub fn get_atom_name(x: &XConn, atom: Atom) -> Option<String> {
    let r = x.conn.get_atom_name(atom).ok()?.reply().ok()?;
    Some(String::from_utf8_lossy(&r.name).into_owned())
}
