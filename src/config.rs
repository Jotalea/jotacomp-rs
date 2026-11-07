// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/config.c (MIT: option defaults), src/backend/backend_common.c (MPL-2.0: dual-Kawase parameter table).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! The compiled-in configuration: every value here is taken from the repo root
//! `picom.conf`, or is the picom default for options that file does not set
//! (`src/config.c` `parse_config`, `set_default_winopts`). Nothing is read at runtime.

#![allow(dead_code)]

// --- backend / sync (picom.conf: backend = "glx", vsync = true, experimental-backends = true)
pub const VSYNC: bool = true;
/// `use-damage` is not set in picom.conf; picom default is true (`src/config.c:492`).
pub const USE_DAMAGE: bool = true;

// --- fading
pub const FADING: bool = true;
pub const FADE_IN_STEP: f64 = 0.04;
pub const FADE_OUT_STEP: f64 = 0.04;
/// milliseconds per fade tick
pub const FADE_DELTA_MS: i64 = 10;

// --- animations
pub const ANIMATIONS: bool = true;
/// picom.conf says `animation-stiffness = 350.0`, but the C parser only reads the key
/// `animation-stiffness-in-tag` (`config_libconfig.c:379`), so the value in effect is the
/// default 200 (`config.c:513`). Verified by frame traces (7.5 % overshoot, not 18 %).
pub const ANIMATION_STIFFNESS: f64 = 200.0;
/// `animation-stiffness-tag-change` is unset; picom default 200 (`src/config.c:514`).
/// Only reachable through the ANIM_NEXT_TAG degenerate path (see NOTES.md §animation 4.3).
pub const ANIMATION_STIFFNESS_TAG_CHANGE: f64 = 200.0;
pub const ANIMATION_DAMPENING: f64 = 18.0;
pub const ANIMATION_WINDOW_MASS: f64 = 1.0;
pub const ANIMATION_CLAMPING: bool = false;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum OpenWindowAnimation {
    None = 0,
    FlyIn,
    SlideUp,
    SlideDown,
    SlideLeft,
    SlideRight,
    SlideIn,
    SlideOut,
    SlideInCenter,
    SlideOutCenter,
    Zoom,
    Minimize,
    Squeeze,
    SqueezeBottom,
    Invalid,
}
pub const ANIMATION_FOR_OPEN_WINDOW: OpenWindowAnimation = OpenWindowAnimation::Zoom;
pub const ANIMATION_FOR_UNMAP_WINDOW: OpenWindowAnimation = OpenWindowAnimation::Zoom;
pub const ANIMATION_FOR_TRANSIENT_WINDOW: OpenWindowAnimation = OpenWindowAnimation::Zoom;
/// unset → picom default `none` (`src/config.c:511-512`)
pub const ANIMATION_FOR_NEXT_TAG: OpenWindowAnimation = OpenWindowAnimation::None;
pub const ANIMATION_FOR_PREV_TAG: OpenWindowAnimation = OpenWindowAnimation::None;
pub const ENABLE_FADING_NEXT_TAG: bool = false;

// --- opacity
pub const INACTIVE_OPACITY: f64 = 0.9;
pub const ACTIVE_OPACITY: f64 = 0.99;
pub const INACTIVE_OPACITY_OVERRIDE: bool = false;
/// Deviation (performance): an opacity target at or above this is rounded up to 1.0. With
/// `active-opacity = 0.99` the C treats every focused window as translucent (`WMODE_TRANS`),
/// which disables unredirection for fullscreen games, blurs the whole screen behind them for
/// a 1 % contribution, and defeats occlusion culling for everything underneath. 0.99 and 1.0
/// are indistinguishable on screen (0.01 × 255 = 2.5 levels). Set to `1.01` to disable.
pub const OPACITY_SOLID_THRESHOLD: f64 = 0.99;
/// `frame-opacity` unset → default 1.0 (`src/config.c`)
pub const FRAME_OPACITY: f64 = 1.0;
pub const DETECT_CLIENT_OPACITY: bool = true;

// --- corners
pub const CORNER_RADIUS: i32 = 16;
pub const DETECT_ROUNDED_CORNERS: bool = true;

// --- shadows: off. Every other shadow-* option is dead.
pub const SHADOW: bool = false;

// --- blur. The nested `background = false` is never read by the C parser
// (`config_libconfig.c:458-470`): `blur_method = dual_kawase`, strength 16, and blur IS active
// for every `WMODE_TRANS` window not matching `blur-background-exclude`. See NOTES.md §1.
pub const BLUR_METHOD_ACTIVE: bool = true;
pub const BLUR_STRENGTH: i32 = 16;
/// level 16 of `generate_dual_kawase_params` (`backend_common.c:396-454`): iterations 5, offset 4.5
pub const BLUR_ITERATIONS: i32 = 5;
pub const BLUR_OFFSET: f32 = 4.5;
/// `expand = (1 << iterations) * 2 * ceil(offset) + 1` = 321, as (width, height)
pub const BLUR_EXPAND: (i32, i32) = (321, 321);
/// Deviation (performance): iterations on the OpenGL 2.1 fallback (Mali-400/450, GMA,
/// R300). Each iteration is a full pass over the blurred area on fill-rate-bound hardware;
/// 3 is strength ~6 (`generate_dual_kawase_params`). 0 disables the blur there.
pub const BLUR_ITERATIONS_COMPAT: i32 = 3;

/// Iterations and reach for a profile (`gl_create_dual_kawase_blur_context`,
/// `backend_common.c:396-454`): expand `= (1 << iterations) * 2 * ceil(offset) + 1`.
pub fn blur_params(compat: bool) -> (i32, (i32, i32)) {
    let it = if compat { BLUR_ITERATIONS_COMPAT } else { BLUR_ITERATIONS };
    let expand = (1 << it) * 2 * BLUR_OFFSET.ceil() as i32 + 1;
    (it, (expand, expand))
}
pub const BLUR_BACKGROUND_FRAME: bool = false;

// --- general
pub const DETECT_TRANSIENT: bool = true;
pub const DETECT_CLIENT_LEADER: bool = true;
pub const USE_EWMH_ACTIVE_WIN: bool = true;
pub const MARK_WMWIN_FOCUSED: bool = true;
pub const MARK_OVREDIR_FOCUSED: bool = true;
pub const UNREDIR_IF_POSSIBLE: bool = true;
/// `unredir-if-possible-delay` unset → default 0 ms
pub const UNREDIR_IF_POSSIBLE_DELAY_MS: i64 = 0;
