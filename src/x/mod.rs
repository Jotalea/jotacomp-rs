// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c session_init extension setup (MIT).
// Upstream copyright holders and the full derivation table are in NOTICE.

#![allow(dead_code)]
//! X connection, extensions, atoms and property helpers.

pub mod atoms;
pub mod props;
pub mod visual;

use crate::ffi::XDisplay;
use std::os::fd::RawFd;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{self, ConnectionExt as _, Screen, Window};
use x11rb::protocol::{composite, damage, randr, shape, xfixes};
use x11rb::xcb_ffi::XCBConnection;

pub use atoms::Atoms;

pub struct XConn {
    /// The Xlib display; lives for the whole process (needed by GLX).
    pub dpy: XDisplay,
    pub conn: XCBConnection,
    pub screen_num: usize,
    pub root: Window,
    pub root_width: u16,
    pub root_height: u16,
    pub root_depth: u8,
    pub atoms: Atoms,
    pub shape_present: bool,
    pub randr_present: bool,
    pub randr_event_base: u8,
    pub shape_event_base: u8,
    pub damage_event_base: u8,
    pub xfixes_present: bool,
}

#[derive(Debug)]
pub enum XError {
    Connect(String),
    Reply(x11rb::errors::ReplyError),
    Conn(x11rb::errors::ConnectionError),
    Missing(&'static str),
}

impl From<x11rb::errors::ReplyError> for XError {
    fn from(e: x11rb::errors::ReplyError) -> Self {
        XError::Reply(e)
    }
}
impl From<x11rb::errors::ConnectionError> for XError {
    fn from(e: x11rb::errors::ConnectionError) -> Self {
        XError::Conn(e)
    }
}
impl From<x11rb::errors::ReplyOrIdError> for XError {
    fn from(e: x11rb::errors::ReplyOrIdError) -> Self {
        match e {
            x11rb::errors::ReplyOrIdError::ConnectionError(c) => XError::Conn(c),
            x11rb::errors::ReplyOrIdError::X11Error(x) => {
                XError::Reply(x11rb::errors::ReplyError::X11Error(x))
            }
            x11rb::errors::ReplyOrIdError::IdsExhausted => XError::Connect("ids exhausted".into()),
        }
    }
}

impl XConn {
    pub fn connect() -> Result<XConn, XError> {
        let dpy = XDisplay::open().ok_or_else(|| XError::Connect("XOpenDisplay failed".into()))?;
        let screen_num = dpy.screen as usize;
        // SAFETY: the xcb_connection_t belongs to the Xlib display, which we never close
        // before the process exits; we set XCB as the event queue owner in `XDisplay::open`,
        // so x11rb is the sole reader of events. `should_drop_connection = false` because
        // Xlib owns it.
        let conn = unsafe { XCBConnection::from_raw_xcb_connection(dpy.xcb_connection(), false) }
            .map_err(|e| XError::Connect(format!("{e}")))?;
        let screen: &Screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let (root_width, root_height, root_depth) =
            (screen.width_in_pixels, screen.height_in_pixels, screen.root_depth);

        // Extensions: picom requires composite, damage, render, xfixes; shape and randr optional
        // (`session_init`, src/picom.c). Query versions the way picom does.
        composite::query_version(&conn, 0, 4)?.reply()?;
        conn.extension_information(composite::X11_EXTENSION_NAME)?
            .ok_or(XError::Missing("Composite"))?;
        let dmg_info = conn
            .extension_information(damage::X11_EXTENSION_NAME)?
            .ok_or(XError::Missing("Damage"))?;
        damage::query_version(&conn, 1, 1)?.reply()?;
        let xfixes_info = conn.extension_information(xfixes::X11_EXTENSION_NAME)?;
        let xfixes_present = xfixes_info.is_some();
        if xfixes_present {
            xfixes::query_version(&conn, 5, 0)?.reply()?;
        }
        let shape_info = conn.extension_information(shape::X11_EXTENSION_NAME)?;
        let shape_present = shape_info.is_some();
        if shape_present {
            shape::query_version(&conn)?.reply()?;
        }
        let randr_info = conn.extension_information(randr::X11_EXTENSION_NAME)?;
        let randr_present = randr_info.is_some();
        if randr_present {
            randr::query_version(&conn, 1, 5)?.reply()?;
        }
        let atoms = Atoms::intern(&conn, screen_num)?;
        Ok(XConn {
            dpy,
            conn,
            screen_num,
            root,
            root_width,
            root_height,
            root_depth,
            atoms,
            shape_present,
            randr_present,
            randr_event_base: randr_info.map(|i| i.first_event).unwrap_or(0),
            shape_event_base: shape_info.map(|i| i.first_event).unwrap_or(0),
            damage_event_base: dmg_info.first_event,
            xfixes_present,
        })
    }

    pub fn fd(&self) -> RawFd {
        use std::os::fd::AsRawFd;
        self.conn.as_raw_fd()
    }

    pub fn screen(&self) -> &Screen {
        &self.conn.setup().roots[self.screen_num]
    }

    pub fn flush(&self) {
        let _ = self.conn.flush();
    }

    /// Fire-and-forget request with the error swallowed (the C uses unchecked requests and
    /// a global error handler that logs; we log at debug level in the event loop).
    pub fn change_event_mask(&self, w: Window, mask: xproto::EventMask) {
        let _ = self.conn.change_window_attributes(
            w,
            &xproto::ChangeWindowAttributesAux::new().event_mask(mask),
        );
    }
}
