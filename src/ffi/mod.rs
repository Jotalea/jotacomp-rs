// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/picom.c xerror (MIT); GLX constants and signatures come from the system GL headers.
// Upstream copyright holders and the full derivation table are in NOTICE.

//! The only `unsafe` FFI in the program: Xlib connection setup and GLX.
//!
//! Why Xlib at all: GLX entry points take an Xlib `Display*`. picom does the same
//! thing (`XOpenDisplay` + `XGetXCBConnection`, `src/picom.c` `main`), and so do we:
//! the xcb connection that x11rb drives is the one owned by the Xlib display.
//!
//! Invariants relied on throughout:
//! - `Display` outlives every GLX object created from it (it is never closed until exit).
//! - Only one thread ever touches the GL context (the main thread); GLX contexts are
//!   thread-affine.
//! - After `XSetEventQueueOwner(XCBOwnsEventQueue)` Xlib must never be asked to read
//!   events; we only pass the `Display*` to GLX, which does its own protocol on the side.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::ptr;

pub type Display = c_void;
pub type XID = libc::c_ulong;
pub type Bool = c_int;
pub type GLXFBConfig = *mut c_void;
pub type GLXContext = *mut c_void;
pub type GLXDrawable = XID;
pub type GLXPixmap = XID;
pub type Pixmap = XID;
pub type Window = XID;

pub const XCB_OWNS_EVENT_QUEUE: c_int = 1;

#[repr(C)]
pub struct XVisualInfo {
    pub visual: *mut c_void,
    pub visualid: XID,
    pub screen: c_int,
    pub depth: c_int,
    pub class: c_int,
    pub red_mask: libc::c_ulong,
    pub green_mask: libc::c_ulong,
    pub blue_mask: libc::c_ulong,
    pub colormap_size: c_int,
    pub bits_per_rgb: c_int,
}

// GLX enumerants (values from /usr/include/GL/glx.h and glxext.h)
pub const GLX_RGBA: c_int = 4;
pub const GLX_DOUBLEBUFFER: c_int = 5;
pub const GLX_STEREO: c_int = 6;
pub const GLX_AUX_BUFFERS: c_int = 7;
pub const GLX_RED_SIZE: c_int = 8;
pub const GLX_GREEN_SIZE: c_int = 9;
pub const GLX_BLUE_SIZE: c_int = 10;
pub const GLX_ALPHA_SIZE: c_int = 11;
pub const GLX_DEPTH_SIZE: c_int = 12;
pub const GLX_STENCIL_SIZE: c_int = 13;
pub const GLX_BUFFER_SIZE: c_int = 2;
pub const GLX_CONFIG_CAVEAT: c_int = 0x20;
pub const GLX_DONT_CARE: c_int = -1; // 0xFFFFFFFF as int
pub const GLX_X_VISUAL_TYPE: c_int = 0x22;
pub const GLX_WINDOW_BIT: c_int = 0x1;
pub const GLX_PIXMAP_BIT: c_int = 0x2;
pub const GLX_NONE: c_int = 0x8000;
pub const GLX_TRUE_COLOR: c_int = 0x8002;
pub const GLX_VISUAL_ID: c_int = 0x800B;
pub const GLX_DRAWABLE_TYPE: c_int = 0x8010;
pub const GLX_RENDER_TYPE: c_int = 0x8011;
pub const GLX_X_RENDERABLE: c_int = 0x8012;
pub const GLX_FBCONFIG_ID: c_int = 0x8013;
pub const GLX_RGBA_BIT: c_int = 0x1;
pub const GLX_RGBA_TYPE: c_int = 0x8014;
pub const GLX_SAMPLE_BUFFERS: c_int = 100000;
pub const GLX_SAMPLES: c_int = 100001;
pub const GLX_BIND_TO_TEXTURE_RGB_EXT: c_int = 0x20D0;
pub const GLX_BIND_TO_TEXTURE_RGBA_EXT: c_int = 0x20D1;
pub const GLX_BIND_TO_TEXTURE_TARGETS_EXT: c_int = 0x20D3;
pub const GLX_Y_INVERTED_EXT: c_int = 0x20D4;
pub const GLX_TEXTURE_FORMAT_EXT: c_int = 0x20D5;
pub const GLX_TEXTURE_TARGET_EXT: c_int = 0x20D6;
pub const GLX_TEXTURE_FORMAT_RGB_EXT: c_int = 0x20D9;
pub const GLX_TEXTURE_FORMAT_RGBA_EXT: c_int = 0x20DA;
pub const GLX_TEXTURE_2D_EXT: c_int = 0x20DC;
pub const GLX_TEXTURE_2D_BIT_EXT: c_int = 0x2;
pub const GLX_FRONT_LEFT_EXT: c_int = 0x20DE;
pub const GLX_CONTEXT_MAJOR_VERSION_ARB: c_int = 0x2091;
pub const GLX_CONTEXT_MINOR_VERSION_ARB: c_int = 0x2092;
pub const GLX_CONTEXT_FLAGS_ARB: c_int = 0x2094;
pub const GLX_CONTEXT_PROFILE_MASK_ARB: c_int = 0x9126;
pub const GLX_CONTEXT_CORE_PROFILE_BIT_ARB: c_int = 0x1;
pub const GLX_CONTEXT_ROBUST_ACCESS_BIT_ARB: c_int = 0x4;
pub const GLX_LOSE_CONTEXT_ON_RESET_ARB: c_int = 0x8252;
pub const GLX_CONTEXT_RESET_NOTIFICATION_STRATEGY_ARB: c_int = 0x8256;
pub const GLX_BACK_BUFFER_AGE_EXT: c_int = 0x20F4;

#[repr(C)]
pub struct XErrorEvent {
    pub type_: c_int,
    pub display: *mut Display,
    pub resourceid: XID,
    pub serial: libc::c_ulong,
    pub error_code: u8,
    pub request_code: u8,
    pub minor_code: u8,
}
pub type XErrorHandler = unsafe extern "C" fn(*mut Display, *mut XErrorEvent) -> c_int;

/// `xerror` (`src/picom.c:1031`): log and continue. Xlib's default handler calls exit().
unsafe extern "C" fn xerror(_dpy: *mut Display, ev: *mut XErrorEvent) -> c_int {
    if !ev.is_null() {
        let e = &*ev;
        log::debug!(
            "Xlib error: request {}.{} error {} resource {:#x} serial {}",
            e.request_code, e.minor_code, e.error_code, e.resourceid, e.serial
        );
    }
    0
}

#[link(name = "X11")]
extern "C" {
    pub fn XSetErrorHandler(handler: Option<XErrorHandler>) -> Option<XErrorHandler>;
    pub fn XOpenDisplay(name: *const c_char) -> *mut Display;
    pub fn XCloseDisplay(dpy: *mut Display) -> c_int;
    pub fn XDefaultScreen(dpy: *mut Display) -> c_int;
    pub fn XFree(p: *mut c_void) -> c_int;
    pub fn XFlush(dpy: *mut Display) -> c_int;
    pub fn XSync(dpy: *mut Display, discard: Bool) -> c_int;
}

#[link(name = "X11-xcb")]
extern "C" {
    pub fn XGetXCBConnection(dpy: *mut Display) -> *mut c_void;
    pub fn XSetEventQueueOwner(dpy: *mut Display, owner: c_int);
}

#[link(name = "GL")]
extern "C" {
    pub fn glXQueryVersion(dpy: *mut Display, major: *mut c_int, minor: *mut c_int) -> Bool;
    pub fn glXQueryExtensionsString(dpy: *mut Display, screen: c_int) -> *const c_char;
    pub fn glXGetFBConfigs(dpy: *mut Display, screen: c_int, nelements: *mut c_int) -> *mut GLXFBConfig;
    pub fn glXChooseFBConfig(
        dpy: *mut Display,
        screen: c_int,
        attrib_list: *const c_int,
        nelements: *mut c_int,
    ) -> *mut GLXFBConfig;
    pub fn glXGetFBConfigAttrib(
        dpy: *mut Display,
        config: GLXFBConfig,
        attribute: c_int,
        value: *mut c_int,
    ) -> c_int;
    pub fn glXGetVisualFromFBConfig(dpy: *mut Display, config: GLXFBConfig) -> *mut XVisualInfo;
    pub fn glXCreatePixmap(
        dpy: *mut Display,
        config: GLXFBConfig,
        pixmap: Pixmap,
        attrib_list: *const c_int,
    ) -> GLXPixmap;
    pub fn glXDestroyPixmap(dpy: *mut Display, pixmap: GLXPixmap);
    pub fn glXMakeCurrent(dpy: *mut Display, drawable: GLXDrawable, ctx: GLXContext) -> Bool;
    pub fn glXDestroyContext(dpy: *mut Display, ctx: GLXContext);
    /// GLX 1.3 legacy context creation: the highest version the driver offers, compatibility
    /// profile. Used only when `GLX_ARB_create_context` is missing.
    pub fn glXCreateNewContext(
        dpy: *mut Display,
        config: GLXFBConfig,
        render_type: c_int,
        share_list: GLXContext,
        direct: Bool,
    ) -> GLXContext;
    pub fn glXSwapBuffers(dpy: *mut Display, drawable: GLXDrawable);
    pub fn glXQueryDrawable(dpy: *mut Display, draw: GLXDrawable, attribute: c_int, value: *mut c_uint);
    pub fn glXGetProcAddress(name: *const u8) -> Option<unsafe extern "C" fn()>;
    pub fn glXWaitX();
    pub fn glXWaitGL();
    pub fn glXGetCurrentContext() -> GLXContext;
}

pub type PfnCreateContextAttribsArb = unsafe extern "C" fn(
    *mut Display,
    GLXFBConfig,
    GLXContext,
    Bool,
    *const c_int,
) -> GLXContext;
pub type PfnBindTexImageExt = unsafe extern "C" fn(*mut Display, GLXDrawable, c_int, *const c_int);
pub type PfnReleaseTexImageExt = unsafe extern "C" fn(*mut Display, GLXDrawable, c_int);
pub type PfnSwapIntervalExt = unsafe extern "C" fn(*mut Display, GLXDrawable, c_int);
pub type PfnSwapIntervalMesa = unsafe extern "C" fn(c_uint) -> c_int;
pub type PfnSwapIntervalSgi = unsafe extern "C" fn(c_int) -> c_int;
/// `glGetGraphicsResetStatusARB` (GL_ARB_robustness). glow has no binding for it, so it is
/// resolved like the GLX entry points. Returns `GL_NO_ERROR` when the context is healthy.
pub type PfnGetGraphicsResetStatusArb = unsafe extern "C" fn() -> u32;

/// Look up a GLX/GL entry point by name. Returns `None` when the driver does not export it.
pub fn get_proc_address(name: &str) -> Option<unsafe extern "C" fn()> {
    let mut buf = Vec::with_capacity(name.len() + 1);
    buf.extend_from_slice(name.as_bytes());
    buf.push(0);
    // SAFETY: `buf` is NUL-terminated and outlives the call.
    unsafe { glXGetProcAddress(buf.as_ptr()) }
}

/// Cast a looked-up entry point to a typed function pointer.
///
/// SAFETY (caller): `T` must be the exact `unsafe extern "C" fn` signature of `name`.
pub unsafe fn get_proc<T: Copy>(name: &str) -> Option<T> {
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    let p = get_proc_address(name)?;
    Some(std::mem::transmute_copy(&p))
}

pub struct XDisplay {
    pub dpy: *mut Display,
    pub screen: c_int,
}

impl XDisplay {
    /// Open `$DISPLAY` through Xlib and hand the event queue to xcb.
    pub fn open() -> Option<XDisplay> {
        // SAFETY: plain Xlib calls; NULL display name means $DISPLAY.
        unsafe {
            let dpy = XOpenDisplay(ptr::null());
            if dpy.is_null() {
                return None;
            }
            XSetEventQueueOwner(dpy, XCB_OWNS_EVENT_QUEUE);
            XSetErrorHandler(Some(xerror));
            let screen = XDefaultScreen(dpy);
            Some(XDisplay { dpy, screen })
        }
    }

    /// The `xcb_connection_t*` behind this display, for `x11rb::xcb_ffi::XCBConnection`.
    pub fn xcb_connection(&self) -> *mut c_void {
        // SAFETY: dpy is a valid open display.
        unsafe { XGetXCBConnection(self.dpy) }
    }

    pub fn glx_extensions(&self) -> String {
        // SAFETY: valid dpy/screen; the returned string is owned by libGL and static.
        unsafe {
            let p = glXQueryExtensionsString(self.dpy, self.screen);
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }
}
