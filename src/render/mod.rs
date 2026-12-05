// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/backend/gl/glx.c (MIT); src/backend/gl/gl_common.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

#![allow(dead_code)]
//! The GL backend: a port of `src/backend/gl/glx.c` + `gl_common.c` restricted to what
//! this configuration reaches (no shadows, no custom shaders, no dim/invert).
//!
//! This module and `ffi` are the only places with `unsafe`: every `glow` entry point is
//! `unsafe fn`, and GLX object lifetimes are managed by hand. Invariants:
//! - the GLX context is current on the main thread for the whole life of `Renderer`;
//! - every `Image` was created by this `Renderer` and is released through it;
//! - `Display*` (from `XConn`) outlives the `Renderer`.

pub mod blur;
pub mod shaders;
pub mod shaders_compat;

use crate::ffi::{self, GLXContext, GLXFBConfig, GLXPixmap};
use crate::region::{Rect, Region};
use crate::x::visual::{VisualCache, VisualInfo};
use crate::x::XConn;
use glow::HasContext;
use std::collections::HashMap;
use std::ffi::c_int;
use x11rb::protocol::xproto::{Pixmap, Visualid, Window};

// GL enumerants glow does not name
const GL_BGR: u32 = 0x80E0;

#[derive(Debug)]
pub struct GlError(pub String);

/// Which GL feature level the renderer runs on. Chosen once at context creation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// OpenGL 3.3 core with the verbatim picom shaders (`shaders.rs`). The default.
    Core33,
    /// OpenGL 2.1 + `GL_ARB_framebuffer_object`, GLSL 1.20 (`shaders_compat.rs`): no vertex
    /// array objects, no `GL_RED` render targets, no `GL_CLAMP_TO_BORDER`. Taken when a 3.3
    /// core context cannot be created (GMA/Ironlake, R300–R500, GeForce 6/7, Mali-400/450
    /// through Mesa's lima) or when `JOTACOMP_GL_COMPAT` is set.
    Compat21,
}

/// One vertex buffer + index buffer pair with the layout every draw uses:
/// `[x, y]` or `[x, y, u, v]` as `GL_INT`, converted to float. On `Core33` the attribute
/// state lives in a VAO; on `Compat21` it is global and re-specified before each draw.
#[derive(Clone, Copy)]
pub(super) struct Geometry {
    vao: Option<glow::VertexArray>,
    vbo: glow::Buffer,
    ibo: glow::Buffer,
}

impl Geometry {
    unsafe fn new(gl: &glow::Context, profile: Profile) -> Result<Geometry, GlError> {
        let vao = match profile {
            Profile::Core33 => Some(gl.create_vertex_array().map_err(GlError)?),
            Profile::Compat21 => None,
        };
        Ok(Geometry { vao, vbo: gl.create_buffer().map_err(GlError)?, ibo: gl.create_buffer().map_err(GlError)? })
    }

    /// Bind for uploading new vertex data: after `buffer_data` the caller runs `set_layout`.
    unsafe fn bind_for_upload(&self, gl: &glow::Context) {
        if let Some(v) = self.vao {
            gl.bind_vertex_array(Some(v));
        }
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ibo));
    }

    /// Enable and point the attributes at the currently bound `vbo`.
    unsafe fn set_layout(gl: &glow::Context, with_texcoord: bool) {
        gl.enable_vertex_attrib_array(0);
        if with_texcoord {
            gl.enable_vertex_attrib_array(1);
            // GL_INT converted to float (glVertexAttribPointer, not the I variant)
            gl.vertex_attrib_pointer_f32(0, 2, glow::INT, false, 16, 0);
            gl.vertex_attrib_pointer_f32(1, 2, glow::INT, false, 16, 8);
        } else {
            gl.vertex_attrib_pointer_f32(0, 2, glow::INT, false, 8, 0);
        }
    }

    /// Re-select geometry that was uploaded earlier (the blur passes alternate between two).
    unsafe fn bind_for_draw(&self, gl: &glow::Context, with_texcoord: bool) {
        match self.vao {
            Some(v) => gl.bind_vertex_array(Some(v)),
            None => {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ibo));
                Geometry::set_layout(gl, with_texcoord);
            }
        }
    }

    unsafe fn unbind(&self, gl: &glow::Context, with_texcoord: bool) {
        gl.disable_vertex_attrib_array(0);
        if with_texcoord {
            gl.disable_vertex_attrib_array(1);
        }
        if self.vao.is_some() {
            gl.bind_vertex_array(None);
        }
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        if let Some(v) = self.vao {
            gl.delete_vertex_array(v);
        }
        gl.delete_buffer(self.vbo);
        gl.delete_buffer(self.ibo);
    }
}

/// `struct gl_texture` + `struct backend_image` (`gl_common.h:81-92`, `backend_common.h`).
pub struct Image {
    pub texture: glow::Texture,
    pub width: i32,
    pub height: i32,
    pub y_inverted: bool,
    pub has_alpha: bool,
    /// texture-from-pixmap binding (None for textures we own, e.g. decoupled copies)
    glxpixmap: GLXPixmap,
    pixmap: Pixmap,
    owned: bool,
    // image properties (`struct backend_image`)
    pub opacity: f64,
    pub dim: f64,
    pub color_inverted: bool,
    pub corner_radius: f64,
    pub border_width: i32,
    pub max_brightness: f64,
}

struct FbConfigInfo {
    cfg: GLXFBConfig,
    texture_tgts: c_int,
    texture_fmt: c_int,
    y_inverted: bool,
}

struct WinShader {
    prog: glow::Program,
    opacity: Option<glow::UniformLocation>,
    invert_color: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    dim: Option<glow::UniformLocation>,
    brightness: Option<glow::UniformLocation>,
    max_brightness: Option<glow::UniformLocation>,
    corner_radius: Option<glow::UniformLocation>,
    border_width: Option<glow::UniformLocation>,
    mask_tex: Option<glow::UniformLocation>,
    mask_offset: Option<glow::UniformLocation>,
    mask_inverted: Option<glow::UniformLocation>,
    mask_corner_radius: Option<glow::UniformLocation>,
    // Compat21 only (None on Core33, where the shader uses textureSize/texelFetch)
    tex_size: Option<glow::UniformLocation>,
    uv_scale: Option<glow::UniformLocation>,
    mask_size: Option<glow::UniformLocation>,
    mask_has_border: Option<glow::UniformLocation>,
}

/// The interior program (`WIN_SHADER_SIMPLE_FRAG`).
struct SimpleShader {
    prog: glow::Program,
    opacity: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    // Compat21 only
    uv_scale: Option<glow::UniformLocation>,
}

pub struct Renderer {
    pub(super) profile: Profile,
    /// `GL_DRAW_FRAMEBUFFER` on Core33, `GL_FRAMEBUFFER` on Compat21 (the former is GL 3.0).
    pub(super) fb_target: u32,
    pub(super) gl: glow::Context,
    dpy: *mut ffi::Display,
    screen: c_int,
    target: Window,
    ctx: GLXContext,
    bind_tex_image: ffi::PfnBindTexImageExt,
    release_tex_image: ffi::PfnReleaseTexImageExt,
    has_buffer_age: bool,
    is_nvidia: bool,
    /// texture-from-pixmap copies the pixmap at bind time (software GL: llvmpipe in a VM)
    /// instead of sharing its storage, so damaged windows must be bound again
    copy_tfp: bool,
    /// `glGetGraphicsResetStatusARB`; `None` when GL_ARB_robustness is absent, in which case
    /// the C's `gl_device_status` also always reports DEVICE_STATUS_NORMAL
    /// (`gl_common.c:1365-1373`).
    get_reset_status: Option<ffi::PfnGetGraphicsResetStatusArb>,
    pub width: i32,
    pub height: i32,
    pub(super) back_fbo: glow::Framebuffer,
    pub(super) back_texture: glow::Texture,
    back_format: u32,
    pub(super) default_mask_texture: glow::Texture,
    /// Compat21: 1×1 opaque black bound to the `brightness` sampler unit. On Core33 that unit
    /// has no texture and samples as (0,0,0,1); this makes the fallback do the same explicitly.
    black_texture: Option<glow::Texture>,
    win_shader: WinShader,
    simple_shader: SimpleShader,
    fill_prog: glow::Program,
    fill_color_loc: Option<glow::UniformLocation>,
    present_prog: glow::Program,
    geom: Geometry,
    fbconfig_cache: HashMap<Visualid, Option<FbConfigInfo>>,
    blur_ctx: Option<blur::BlurContext>,
    projection: [f32; 16],
    pub(super) coord_buf: Vec<i32>,
    pub(super) index_buf: Vec<u32>,
    byte_buf: Vec<u8>,
    /// `GL_ARB_sync` (core in 3.2): `present` leaves a fence behind instead of `glFinish`ing,
    /// and `wait_previous_frame` waits on it with a bounded timeout so the event loop keeps
    /// running while the GPU is busy with other clients' work.
    has_sync: bool,
    fence: Option<glow::Fence>,
    /// `GL_ARB_timer_query`: one `GL_TIME_ELAPSED` query per frame, read back a frame later.
    timer_queries: Option<[glow::Query; 2]>,
    timer_slot: usize,
    timer_pending: [bool; 2],
    /// a query was begun for the frame being drawn
    timer_active: bool,
    /// GPU time of the most recently completed frame, in nanoseconds.
    pub gpu_ns: Option<u64>,
    /// `glGetError` after every draw forces a sync with threaded drivers; only on request.
    pub(super) debug_gl: bool,
}

fn has_ext(exts: &str, name: &str) -> bool {
    exts.split(' ').any(|e| e == name)
}

impl Renderer {
    /// `glx_init` + `gl_init`.
    pub fn new(x: &XConn, target: Window) -> Result<Renderer, GlError> {
        let dpy = x.dpy.dpy;
        let screen = x.dpy.screen;
        let exts = x.dpy.glx_extensions();
        if !has_ext(&exts, "GLX_EXT_texture_from_pixmap") {
            return Err(GlError("GLX_EXT_texture_from_pixmap missing".into()));
        }
        let has_create_context = has_ext(&exts, "GLX_ARB_create_context");
        let has_robustness = has_ext(&exts, "GLX_ARB_create_context_robustness");
        // `JOTACOMP_GL_COMPAT=1` skips the 3.3 core attempt (testing the fallback on modern GPUs).
        let force_compat = std::env::var_os("JOTACOMP_GL_COMPAT").is_some_and(|v| !v.is_empty() && v != "0");
        // SAFETY: names/signatures match glxext.h.
        let (create_ctx, bind_tex_image, release_tex_image) = unsafe {
            (
                if has_create_context {
                    ffi::get_proc::<ffi::PfnCreateContextAttribsArb>("glXCreateContextAttribsARB")
                } else {
                    None
                },
                ffi::get_proc::<ffi::PfnBindTexImageExt>("glXBindTexImageEXT"),
                ffi::get_proc::<ffi::PfnReleaseTexImageExt>("glXReleaseTexImageEXT"),
            )
        };
        let bind_tex_image = bind_tex_image.ok_or_else(|| GlError("no glXBindTexImageEXT".into()))?;
        let release_tex_image =
            release_tex_image.ok_or_else(|| GlError("no glXReleaseTexImageEXT".into()))?;

        // Context FBConfig: first config whose GLX_VISUAL_ID is the root visual
        // (`glx.c:295-328`). Direct, robustness reset strategy when available. Tried in order:
        // 3.3 core (the C's only choice), then 2.1 through the same entry point, then the
        // GLX 1.3 `glXCreateNewContext` for drivers without GLX_ARB_create_context at all.
        // Each failed attempt raises an async GLXBadFBConfig that `ffi::xerror` swallows.
        let root_visual = x.screen().root_visual;
        let (ctx, profile) = unsafe {
            // SAFETY: dpy valid; cfg list freed with XFree after use.
            let mut n = 0;
            let cfgs = ffi::glXGetFBConfigs(dpy, screen, &mut n);
            if cfgs.is_null() {
                return Err(GlError("glXGetFBConfigs failed".into()));
            }
            let mut ctx: GLXContext = std::ptr::null_mut();
            let mut profile = Profile::Core33;
            for i in 0..n as usize {
                let cfg = *cfgs.add(i);
                let mut vid = 0;
                if ffi::glXGetFBConfigAttrib(dpy, cfg, ffi::GLX_VISUAL_ID, &mut vid) != 0 {
                    continue;
                }
                if vid as u32 != root_visual {
                    continue;
                }
                if let Some(create_ctx) = create_ctx {
                    if !force_compat {
                        let mut attrs = [
                            ffi::GLX_CONTEXT_MAJOR_VERSION_ARB,
                            3,
                            ffi::GLX_CONTEXT_MINOR_VERSION_ARB,
                            3,
                            ffi::GLX_CONTEXT_PROFILE_MASK_ARB,
                            ffi::GLX_CONTEXT_CORE_PROFILE_BIT_ARB,
                            0,
                            0,
                            0,
                        ];
                        if has_robustness {
                            attrs[6] = ffi::GLX_CONTEXT_RESET_NOTIFICATION_STRATEGY_ARB;
                            attrs[7] = ffi::GLX_LOSE_CONTEXT_ON_RESET_ARB;
                        }
                        ctx = create_ctx(dpy, cfg, std::ptr::null_mut(), 1, attrs.as_ptr());
                    }
                    if ctx.is_null() {
                        // No profile mask: it is only defined for 3.2+ requests.
                        let mut attrs = [
                            ffi::GLX_CONTEXT_MAJOR_VERSION_ARB,
                            2,
                            ffi::GLX_CONTEXT_MINOR_VERSION_ARB,
                            1,
                            0,
                            0,
                            0,
                        ];
                        if has_robustness {
                            attrs[4] = ffi::GLX_CONTEXT_RESET_NOTIFICATION_STRATEGY_ARB;
                            attrs[5] = ffi::GLX_LOSE_CONTEXT_ON_RESET_ARB;
                        }
                        ctx = create_ctx(dpy, cfg, std::ptr::null_mut(), 1, attrs.as_ptr());
                        profile = Profile::Compat21;
                    }
                }
                if ctx.is_null() {
                    ctx = ffi::glXCreateNewContext(dpy, cfg, ffi::GLX_RGBA_TYPE, std::ptr::null_mut(), 1);
                    profile = Profile::Compat21;
                }
                break;
            }
            ffi::XFree(cfgs as *mut _);
            if ctx.is_null() {
                return Err(GlError("failed to create GLX context for root visual".into()));
            }
            if ffi::glXMakeCurrent(dpy, target as ffi::GLXDrawable, ctx) == 0 {
                ffi::glXDestroyContext(dpy, ctx);
                return Err(GlError("glXMakeCurrent failed".into()));
            }
            (ctx, profile)
        };
        // SAFETY: the context is current; loader resolves through glXGetProcAddress.
        let gl = unsafe {
            glow::Context::from_loader_function(|s| {
                ffi::get_proc_address(s).map(|f| f as *const _).unwrap_or(std::ptr::null())
            })
        };

        // GPU reset detection (`gl_init`, `gl_common.c:954`; `gl_device_status`,
        // `gl_common.c:1365`). Reporting needs both the GLX context flag requested above and
        // the GL extension.
        let has_gl_robustness = gl.supported_extensions().contains("GL_ARB_robustness");
        // SAFETY: the name and signature match GL_ARB_robustness.
        let get_reset_status = if has_gl_robustness {
            unsafe { ffi::get_proc::<ffi::PfnGetGraphicsResetStatusArb>("glGetGraphicsResetStatusARB") }
        } else {
            None
        };
        log::info!(
            "GPU reset detection: GLX_ARB_create_context_robustness={}, GL_ARB_robustness={}, entry point={}",
            has_robustness,
            has_gl_robustness,
            get_reset_status.is_some()
        );

        // vsync: MESA -> SGI -> EXT (`glx.c:215-229`)
        unsafe {
            let interval = if crate::config::VSYNC { 1 } else { 0 };
            let mut ok = false;
            if has_ext(&exts, "GLX_MESA_swap_control") {
                if let Some(f) = ffi::get_proc::<ffi::PfnSwapIntervalMesa>("glXSwapIntervalMESA") {
                    ok = f(interval as u32) == 0;
                }
            }
            if !ok && has_ext(&exts, "GLX_SGI_swap_control") {
                if let Some(f) = ffi::get_proc::<ffi::PfnSwapIntervalSgi>("glXSwapIntervalSGI") {
                    ok = f(interval) == 0;
                }
            }
            if !ok && has_ext(&exts, "GLX_EXT_swap_control") {
                if let Some(f) = ffi::get_proc::<ffi::PfnSwapIntervalExt>("glXSwapIntervalEXT") {
                    f(dpy, target as ffi::GLXDrawable, interval);
                    ok = true;
                }
            }
            if !ok && crate::config::VSYNC {
                log::error!("Failed to enable vsync.");
            }
        }

        // ---- gl_init (`gl_common.c:811-959`)
        let (width, height) = (x.root_width as i32, x.root_height as i32);
        let fb_target = match profile {
            Profile::Core33 => glow::DRAW_FRAMEBUFFER,
            Profile::Compat21 => glow::FRAMEBUFFER,
        };
        unsafe {
            let vendor = gl.get_parameter_string(glow::VENDOR);
            let is_nvidia = vendor == "NVIDIA Corporation";
            let copy_tfp = {
                let r = gl.get_parameter_string(glow::RENDERER).to_lowercase();
                ["llvmpipe", "softpipe", "swrast"].iter().any(|n| r.contains(n))
                    || std::env::var_os("JOTACOMP_REBIND_PIXMAP").is_some_and(|v| v == "1")
            };
            if copy_tfp {
                log::info!("software GL: re-binding window pixmaps on damage");
            }
            log::info!(
                "GL vendor: {vendor}, renderer: {}, version: {}, profile: {profile:?}",
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION)
            );
            if profile == Profile::Compat21 {
                let v = gl.version();
                let gl_exts = gl.supported_extensions();
                if v.major < 3 && !gl_exts.contains("GL_ARB_framebuffer_object") {
                    return Err(GlError("OpenGL 2.1 fallback needs GL_ARB_framebuffer_object".into()));
                }
                if v.major < 2 {
                    return Err(GlError(format!("OpenGL {}.{} is too old (need 2.1)", v.major, v.minor)));
                }
                if v.major < 3 && !gl_exts.contains("GL_ARB_texture_non_power_of_two") {
                    log::warn!("GL_ARB_texture_non_power_of_two missing: window textures may fall back to software");
                }
            }

            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::STENCIL_TEST);
            gl.stencil_mask(0x1);
            gl.stencil_func(glow::EQUAL, 0x1, 0x1);

            let mut vp = [0i32; 2];
            gl.get_parameter_i32_slice(glow::MAX_VIEWPORT_DIMS, &mut vp);
            gl.viewport(0, 0, vp[0], vp[1]);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
            // column-major projection: identity pixel mapping, y up (`gl_common.c:873-876`)
            let projection: [f32; 16] = [
                2.0 / vp[0] as f32, 0.0, 0.0, 0.0, //
                0.0, 2.0 / vp[1] as f32, 0.0, 0.0, //
                0.0, 0.0, 0.0, 0.0, //
                -1.0, -1.0, 0.0, 1.0,
            ];

            let back_fbo = gl.create_framebuffer().map_err(GlError)?;
            let back_texture = gl.create_texture().map_err(GlError)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(back_texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);

            // 1×1 white mask (`gl_common.c:895-905`): GL_RED on 3.3, RGBA on the fallback
            let (mask_ifmt, mask_fmt) = mask_format(profile);
            let default_mask_texture = new_texture(&gl, profile)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(default_mask_texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                mask_ifmt as i32,
                1,
                1,
                0,
                mask_fmt,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&[0xffu8; 4][..if mask_fmt == glow::RED { 1 } else { 4 }])),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            let black_texture = match profile {
                Profile::Core33 => None,
                Profile::Compat21 => {
                    let t = new_texture(&gl, profile)?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA as i32,
                        1,
                        1,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&[0, 0, 0, 0xff])),
                    );
                    gl.bind_texture(glow::TEXTURE_2D, None);
                    Some(t)
                }
            };

            // window shader: vertex_shader + (win_shader_glsl, masking_glsl, win_shader_default)
            let prog = match profile {
                Profile::Core33 => create_program(
                    &gl,
                    &[shaders::VERTEX_SHADER],
                    &[shaders::WIN_SHADER_GLSL, shaders::MASKING_GLSL, shaders::WIN_SHADER_DEFAULT],
                    &[],
                )?,
                Profile::Compat21 => create_program(
                    &gl,
                    &[shaders_compat::VERTEX_SHADER],
                    &[shaders_compat::WIN_SHADER_GLSL, shaders_compat::MASKING_GLSL, shaders_compat::WIN_SHADER_DEFAULT],
                    WIN_ATTRIBS,
                )?,
            };
            let u = |name: &str| gl.get_uniform_location(prog, name);
            let win_shader = WinShader {
                prog,
                opacity: u("opacity"),
                invert_color: u("invert_color"),
                tex: u("tex"),
                dim: u("dim"),
                brightness: u("brightness"),
                max_brightness: u("max_brightness"),
                corner_radius: u("corner_radius"),
                border_width: u("border_width"),
                mask_tex: u("mask_tex"),
                mask_offset: u("mask_offset"),
                mask_inverted: u("mask_inverted"),
                mask_corner_radius: u("mask_corner_radius"),
                tex_size: u("tex_size"),
                uv_scale: u("uv_scale"),
                mask_size: u("mask_size"),
                mask_has_border: u("mask_has_border"),
            };
            gl.use_program(Some(prog));
            gl.uniform_matrix_4_f32_slice(u("projection").as_ref(), false, &projection);
            if profile == Profile::Compat21 {
                // `uniform float scale = 1.0` in the 330 source; GLSL 1.20 sets it here
                gl.uniform_1_f32(u("scale").as_ref(), 1.0);
            }
            gl.use_program(None);

            let prog = match profile {
                Profile::Core33 => create_program(&gl, &[shaders::VERTEX_SHADER], &[shaders::WIN_SHADER_SIMPLE_FRAG], &[])?,
                Profile::Compat21 => {
                    create_program(&gl, &[shaders_compat::VERTEX_SHADER], &[shaders_compat::WIN_SHADER_SIMPLE_FRAG], WIN_ATTRIBS)?
                }
            };
            let simple_shader = SimpleShader {
                prog,
                opacity: gl.get_uniform_location(prog, "opacity"),
                tex: gl.get_uniform_location(prog, "tex"),
                uv_scale: gl.get_uniform_location(prog, "uv_scale"),
            };
            gl.use_program(Some(prog));
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(prog, "projection").as_ref(), false, &projection);
            if profile == Profile::Compat21 {
                gl.uniform_1_f32(gl.get_uniform_location(prog, "scale").as_ref(), 1.0);
                // `mask_size` divides in the vertex shader; keep it finite
                gl.uniform_2_f32(gl.get_uniform_location(prog, "mask_size").as_ref(), 1.0, 1.0);
            }
            gl.use_program(None);

            let fill_prog = match profile {
                Profile::Core33 => create_program(&gl, &[shaders::FILL_VERT], &[shaders::FILL_FRAG], &[])?,
                Profile::Compat21 => create_program(
                    &gl,
                    &[shaders_compat::FILL_VERT],
                    &[shaders_compat::FILL_FRAG],
                    &[(shaders_compat::ATTRIB_COORD, "in_coord")],
                )?,
            };
            let fill_color_loc = gl.get_uniform_location(fill_prog, "color");
            gl.use_program(Some(fill_prog));
            gl.uniform_matrix_4_f32_slice(
                gl.get_uniform_location(fill_prog, "projection").as_ref(),
                false,
                &projection,
            );
            gl.use_program(None);

            let present_prog = match profile {
                Profile::Core33 => create_program(&gl, &[shaders::PRESENT_VERTEX_SHADER], &[shaders::DUMMY_FRAG], &[])?,
                Profile::Compat21 => create_program(
                    &gl,
                    &[shaders_compat::PRESENT_VERT],
                    &[shaders_compat::DUMMY_FRAG],
                    &[(shaders_compat::ATTRIB_COORD, "coord")],
                )?,
            };
            gl.use_program(Some(present_prog));
            gl.uniform_1_i32(gl.get_uniform_location(present_prog, "tex").as_ref(), 0);
            gl.uniform_matrix_4_f32_slice(
                gl.get_uniform_location(present_prog, "projection").as_ref(),
                false,
                &projection,
            );
            if profile == Profile::Compat21 {
                gl.uniform_2_f32(gl.get_uniform_location(present_prog, "tex_size").as_ref(), width as f32, height as f32);
            }
            gl.use_program(None);

            // back buffer format: GL_RGB8 then GL_RGBA8 (`gl_common.c:921-939`)
            gl.bind_framebuffer(fb_target, Some(back_fbo));
            gl.draw_buffer(glow::COLOR_ATTACHMENT0);
            let mut back_format = 0;
            for fmt in [glow::RGB8, glow::RGBA8] {
                back_format = fmt;
                gl.bind_texture(glow::TEXTURE_2D, Some(back_texture));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    fmt as i32,
                    width,
                    height,
                    0,
                    GL_BGR,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.framebuffer_texture_2d(
                    fb_target,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(back_texture),
                    0,
                );
                if gl.check_framebuffer_status(fb_target) == glow::FRAMEBUFFER_COMPLETE {
                    log::info!("Using back buffer format {back_format:#x}");
                    break;
                }
            }
            if gl.check_framebuffer_status(fb_target) != glow::FRAMEBUFFER_COMPLETE {
                return Err(GlError("back framebuffer incomplete".into()));
            }
            gl.bind_framebuffer(fb_target, None);

            let geom = Geometry::new(&gl, profile)?;
            check_err(&gl, "gl_init");
            // initialize_blur (picom.c:428-434): the context is created with DUAL_KAWASE always
            let blur_ctx = if crate::config::BLUR_METHOD_ACTIVE { Some(blur::BlurContext::new(&gl, profile, &projection)?) } else { None };

            let v = gl.version();
            let gl_exts = gl.supported_extensions();
            let has_sync = (v.major, v.minor) >= (3, 2) || gl_exts.contains("GL_ARB_sync");
            let has_timer = (v.major, v.minor) >= (3, 3) || gl_exts.contains("GL_ARB_timer_query");
            let timer_queries = if has_timer {
                match (gl.create_query(), gl.create_query()) {
                    (Ok(a), Ok(b)) => Some([a, b]),
                    _ => None,
                }
            } else {
                None
            };
            let debug_gl = std::env::var_os("JOTACOMP_GL_DEBUG").is_some_and(|v| !v.is_empty() && v != "0");
            log::info!(
                "frame sync: {}; GPU timer queries: {}",
                if has_sync { "fence (GL_ARB_sync)" } else { "glFinish" },
                timer_queries.is_some()
            );

            Ok(Renderer {
                profile,
                fb_target,
                gl,
                dpy,
                screen,
                target,
                ctx,
                bind_tex_image,
                release_tex_image,
                has_buffer_age: has_ext(&exts, "GLX_EXT_buffer_age"),
                is_nvidia,
                copy_tfp,
                get_reset_status,
                width,
                height,
                back_fbo,
                back_texture,
                back_format,
                default_mask_texture,
                black_texture,
                win_shader,
                simple_shader,
                fill_prog,
                fill_color_loc,
                present_prog,
                geom,
                fbconfig_cache: HashMap::new(),
                blur_ctx,
                projection,
                coord_buf: Vec::new(),
                index_buf: Vec::new(),
                byte_buf: Vec::new(),
                has_sync,
                fence: None,
                timer_queries,
                timer_slot: 0,
                timer_pending: [false; 2],
                timer_active: false,
                gpu_ns: None,
                debug_gl,
            })
        }
    }

    /// `glx_find_fbconfig` (`glx.c:59-158`). Cached per visual (the C re-queries every bind;
    /// the answer is deterministic).
    fn find_fbconfig(&mut self, visuals: &VisualCache, m: VisualInfo) -> Option<&FbConfigInfo> {
        if !self.fbconfig_cache.contains_key(&m.visual) {
            let r = self.find_fbconfig_uncached(visuals, m);
            self.fbconfig_cache.insert(m.visual, r);
        }
        self.fbconfig_cache.get(&m.visual).unwrap().as_ref()
    }

    fn find_fbconfig_uncached(&self, visuals: &VisualCache, m: VisualInfo) -> Option<FbConfigInfo> {
        const GLX_FRAMEBUFFER_SRGB_CAPABLE_EXT: c_int = 0x20B2;
        let attrs = [
            ffi::GLX_RENDER_TYPE,
            ffi::GLX_RGBA_BIT,
            ffi::GLX_DRAWABLE_TYPE,
            ffi::GLX_PIXMAP_BIT,
            ffi::GLX_X_VISUAL_TYPE,
            ffi::GLX_TRUE_COLOR,
            ffi::GLX_X_RENDERABLE,
            1,
            GLX_FRAMEBUFFER_SRGB_CAPABLE_EXT,
            ffi::GLX_DONT_CARE,
            ffi::GLX_BUFFER_SIZE,
            m.red_size + m.green_size + m.blue_size + m.alpha_size,
            ffi::GLX_RED_SIZE,
            m.red_size,
            ffi::GLX_BLUE_SIZE,
            m.blue_size,
            ffi::GLX_GREEN_SIZE,
            m.green_size,
            ffi::GLX_ALPHA_SIZE,
            m.alpha_size,
            ffi::GLX_STENCIL_SIZE,
            0,
            ffi::GLX_DEPTH_SIZE,
            0,
            0,
        ];
        // SAFETY: attribute list is 0-terminated; cfg list freed with XFree.
        unsafe {
            let mut n = 0;
            let cfgs = ffi::glXChooseFBConfig(self.dpy, self.screen, attrs.as_ptr(), &mut n);
            if cfgs.is_null() {
                return None;
            }
            let get = |cfg: GLXFBConfig, a: c_int| -> Option<c_int> {
                let mut v = 0;
                if ffi::glXGetFBConfigAttrib(self.dpy, cfg, a, &mut v) != 0 {
                    None
                } else {
                    Some(v)
                }
            };
            let mut ret: Option<FbConfigInfo> = None;
            let mut min_cost = i32::MAX;
            for i in 0..n as usize {
                let cfg = *cfgs.add(i);
                let (Some(bufsize), Some(depthbuf), Some(stencil), Some(doublebuf)) = (
                    get(cfg, ffi::GLX_BUFFER_SIZE),
                    get(cfg, ffi::GLX_DEPTH_SIZE),
                    get(cfg, ffi::GLX_STENCIL_SIZE),
                    get(cfg, ffi::GLX_DOUBLEBUFFER),
                ) else {
                    continue;
                };
                if depthbuf + stencil + bufsize * (doublebuf + 1) >= min_cost {
                    continue;
                }
                let (Some(red), Some(green), Some(blue)) =
                    (get(cfg, ffi::GLX_RED_SIZE), get(cfg, ffi::GLX_GREEN_SIZE), get(cfg, ffi::GLX_BLUE_SIZE))
                else {
                    continue;
                };
                if red != m.red_size || green != m.green_size || blue != m.blue_size {
                    continue;
                }
                let (Some(rgb), Some(rgba)) = (
                    get(cfg, ffi::GLX_BIND_TO_TEXTURE_RGB_EXT),
                    get(cfg, ffi::GLX_BIND_TO_TEXTURE_RGBA_EXT),
                ) else {
                    continue;
                };
                if rgb == 0 && rgba == 0 {
                    continue;
                }
                let Some(visual) = get(cfg, ffi::GLX_VISUAL_ID) else { continue };
                if m.visual_depth != -1 && visuals.depth(visual as u32) != m.visual_depth {
                    continue;
                }
                let (Some(texture_tgts), Some(y_inverted)) = (
                    get(cfg, ffi::GLX_BIND_TO_TEXTURE_TARGETS_EXT),
                    get(cfg, ffi::GLX_Y_INVERTED_EXT),
                ) else {
                    continue;
                };
                let texture_fmt = if m.alpha_size != 0 {
                    if rgba != 0 { ffi::GLX_TEXTURE_FORMAT_RGBA_EXT } else { ffi::GLX_TEXTURE_FORMAT_RGB_EXT }
                } else if rgb != 0 {
                    ffi::GLX_TEXTURE_FORMAT_RGB_EXT
                } else {
                    ffi::GLX_TEXTURE_FORMAT_RGBA_EXT
                };
                min_cost = depthbuf + stencil + bufsize * (doublebuf + 1);
                ret = Some(FbConfigInfo { cfg, texture_tgts, texture_fmt, y_inverted: y_inverted != 0 });
            }
            ffi::XFree(cfgs as *mut _);
            ret
        }
    }

    /// `glx_bind_pixmap` (`glx.c:373-465`). Like the C, the pixmap size comes from a
    /// GetGeometry round trip, which also guarantees the server has processed the
    /// NameWindowPixmap before GLX (on its own Xlib request stream) touches the pixmap.
    pub fn bind_pixmap(
        &mut self,
        x: &XConn,
        visuals: &mut VisualCache,
        pixmap: Pixmap,
        visual: Visualid,
        owned: bool,
    ) -> Result<Image, GlError> {
        use x11rb::protocol::xproto::ConnectionExt as _;
        let g = x
            .conn
            .get_geometry(pixmap)
            .map_err(|e| GlError(format!("{e}")))?
            .reply()
            .map_err(|e| GlError(format!("Invalid pixmap {pixmap:#x}: {e}")))?;
        let (width, height) = (g.width as i32, g.height as i32);
        let fmt = visuals.info(visual);
        if fmt.visual_depth > 32 || fmt.visual_depth < 0 {
            return Err(GlError(format!("bad visual depth {}", fmt.visual_depth)));
        }
        let (cfg, texture_tgts, texture_fmt, y_inverted) = {
            let f = self.find_fbconfig(visuals, fmt).ok_or_else(|| GlError("no FBConfig for visual".into()))?;
            (f.cfg, f.texture_tgts, f.texture_fmt, f.y_inverted)
        };
        if texture_tgts & ffi::GLX_TEXTURE_2D_BIT_EXT == 0 {
            return Err(GlError("Cannot bind pixmap to GL_TEXTURE_2D".into()));
        }
        let attrs = [
            ffi::GLX_TEXTURE_FORMAT_EXT,
            texture_fmt,
            ffi::GLX_TEXTURE_TARGET_EXT,
            ffi::GLX_TEXTURE_2D_EXT,
            0,
        ];
        // SAFETY: cfg came from this display; attrs 0-terminated; context current.
        unsafe {
            let glxpixmap = ffi::glXCreatePixmap(self.dpy, cfg, pixmap as ffi::Pixmap, attrs.as_ptr());
            if glxpixmap == 0 {
                return Err(GlError("glXCreatePixmap failed".into()));
            }
            let texture = new_texture(&self.gl, self.profile)?;
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            (self.bind_tex_image)(self.dpy, glxpixmap, ffi::GLX_FRONT_LEFT_EXT, std::ptr::null());
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            self.check("bind_pixmap");
            Ok(Image {
                texture,
                width,
                height,
                y_inverted,
                has_alpha: fmt.alpha_size != 0,
                glxpixmap,
                pixmap,
                owned,
                opacity: 1.0,
                dim: 0.0,
                color_inverted: false,
                corner_radius: 0.0,
                border_width: 0,
                max_brightness: 1.0,
            })
        }
    }

    /// Whether a bound pixmap is a snapshot that `refresh_image` has to renew after damage.
    pub fn copies_pixmaps(&self) -> bool {
        self.copy_tfp
    }

    /// Bind the pixmap to its texture again, picking up its current contents. Only needed
    /// where texture-from-pixmap copies (`copies_pixmaps`); with a GPU the texture shares
    /// the pixmap's storage and this would be wasted work.
    pub fn refresh_image(&mut self, img: &Image) {
        if img.glxpixmap == 0 {
            return;
        }
        // SAFETY: img was created by this renderer; context current.
        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(img.texture));
            (self.release_tex_image)(self.dpy, img.glxpixmap, ffi::GLX_FRONT_LEFT_EXT);
            (self.bind_tex_image)(self.dpy, img.glxpixmap, ffi::GLX_FRONT_LEFT_EXT, std::ptr::null());
            self.gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    /// `gl_release_image_inner` + `glx_release_image`. Returns the X pixmap to free when the
    /// image owned it (the caller frees it on the xcb connection).
    pub fn release_image(&mut self, img: Image) -> Option<Pixmap> {
        // SAFETY: img was created by this renderer; context current.
        unsafe {
            if img.glxpixmap != 0 {
                self.gl.bind_texture(glow::TEXTURE_2D, Some(img.texture));
                (self.release_tex_image)(self.dpy, img.glxpixmap, ffi::GLX_FRONT_LEFT_EXT);
                self.gl.bind_texture(glow::TEXTURE_2D, None);
                ffi::glXDestroyPixmap(self.dpy, img.glxpixmap);
            }
            self.gl.delete_texture(img.texture);
        }
        if img.owned && img.pixmap != 0 {
            Some(img.pixmap)
        } else {
            None
        }
    }

    /// `gl_device_status` (`gl_common.c:1365-1373`): true when the GL context was lost, for
    /// example by a GPU hang or a driver reset across suspend/resume.
    pub fn device_lost(&self) -> bool {
        match self.get_reset_status {
            None => false,
            // SAFETY: the context is current and the entry point takes no arguments.
            Some(f) => unsafe { f() != glow::NO_ERROR },
        }
    }

    /// How far (in pixels, per side) the blur reads beyond the region it writes.
    pub fn blur_expand(&self) -> (i32, i32) {
        match &self.blur_ctx {
            Some(b) => (b.resize_width, b.resize_height),
            None => (0, 0),
        }
    }

    /// Whether this profile's blur does anything (`BLUR_ITERATIONS_COMPAT = 0` turns it off).
    pub fn blur_enabled(&self) -> bool {
        self.blur_ctx.as_ref().is_some_and(|b| !b.textures.is_empty())
    }

    /// `glx_buffer_age`: -1 when unusable.
    pub fn buffer_age(&self) -> i32 {
        if !self.has_buffer_age {
            return -1;
        }
        let mut v: u32 = 0;
        // SAFETY: valid dpy/drawable.
        unsafe { ffi::glXQueryDrawable(self.dpy, self.target as ffi::GLXDrawable, ffi::GLX_BACK_BUFFER_AGE_EXT, &mut v) };
        if v == 0 {
            -1
        } else {
            v as i32
        }
    }

    fn upload_i32(&mut self, target: u32, data: &[i32]) {
        self.byte_buf.clear();
        for v in data {
            self.byte_buf.extend_from_slice(&v.to_ne_bytes());
        }
        // SAFETY: context current.
        unsafe { self.gl.buffer_data_u8_slice(target, &self.byte_buf, glow::STREAM_DRAW) };
    }
    fn upload_u32(&mut self, target: u32, data: &[u32]) {
        self.byte_buf.clear();
        for v in data {
            self.byte_buf.extend_from_slice(&v.to_ne_bytes());
        }
        unsafe { self.gl.buffer_data_u8_slice(target, &self.byte_buf, glow::STREAM_DRAW) };
    }

    /// Start the GPU timer for this frame (no-op without `GL_ARB_timer_query`). Reads back
    /// the result of the frame before last first, so the query never stalls.
    pub fn begin_frame(&mut self) {
        let Some(q) = self.timer_queries else { return };
        let slot = self.timer_slot;
        // SAFETY: context current; the queries belong to it.
        unsafe {
            if self.timer_pending[slot] {
                if self.gl.get_query_parameter_u32(q[slot], glow::QUERY_RESULT_AVAILABLE) != 0 {
                    self.gpu_ns = Some(self.gl.get_query_parameter_u32(q[slot], glow::QUERY_RESULT) as u64);
                    self.timer_pending[slot] = false;
                } else {
                    // still in flight two frames later: skip timing this frame rather than wait
                    self.timer_active = false;
                    return;
                }
            }
            self.gl.begin_query(glow::TIME_ELAPSED, q[slot]);
            self.timer_pending[slot] = true;
            self.timer_active = true;
        }
    }

    fn end_frame_timer(&mut self) {
        if !self.timer_active {
            return;
        }
        self.timer_active = false;
        // SAFETY: context current; a query is active on this target.
        unsafe { self.gl.end_query(glow::TIME_ELAPSED) };
        self.timer_slot ^= 1;
    }

    /// Wait at most `timeout_ns` for the previous frame's GPU work to finish. Returns `true`
    /// while it is still running. Without fences this is always `false` (`present` already
    /// `glFinish`ed).
    pub fn wait_previous_frame(&mut self, timeout_ns: u64) -> bool {
        let Some(f) = self.fence else { return false };
        // SAFETY: the fence belongs to this context.
        // Anything but TIMEOUT_EXPIRED (including WAIT_FAILED) ends the wait.
        let done = unsafe {
            self.gl.client_wait_sync(f, glow::SYNC_FLUSH_COMMANDS_BIT, timeout_ns.min(i32::MAX as u64) as i32)
                != glow::TIMEOUT_EXPIRED
        };
        if done {
            unsafe { self.gl.delete_sync(f) };
            self.fence = None;
        }
        !done
    }

    /// `gl_compose` (`gl_common.c:548-589`): draw `img` with its top-left at `image_dst`,
    /// stretched so that the destination bottom-right is `mask_dst` (when `lerp`), clipped to
    /// `reg_tgt` (screen coordinates), into the back buffer.
    pub fn compose(
        &mut self,
        img: &Image,
        image_dst: (i32, i32),
        mask: Option<&Image>,
        mask_dst: (i32, i32),
        reg_tgt: &Region,
        lerp: bool,
    ) {
        if reg_tgt.is_empty() {
            return;
        }
        let mask_offset = (mask_dst.0 - image_dst.0, mask_dst.1 - image_dst.1);
        // Deviation (performance): `default_post_processing` is the identity everywhere but
        // the corner squares and the border band, so the interior is drawn with the trivial
        // program. Only when the image is not stretched: the C rescales the first rect only
        // (below), and splitting the rects would change which one that is.
        let stretched = lerp && mask_offset != (img.width, img.height);
        if mask.is_none() && !img.color_inverted && img.dim == 0.0 && img.max_brightness >= 1.0 && !stretched {
            let radius = img.corner_radius.ceil() as i32;
            let bw = if img.border_width as f64 > img.corner_radius { 0 } else { img.border_width };
            let (w, h) = (img.width, img.height);
            let mut interior = Region::rect(bw, bw, w - 2 * bw, h - 2 * bw);
            if radius > 0 {
                let c = radius;
                let corners = Region::from_rects(&[
                    Rect::new(0, 0, c, c),
                    Rect::new(w - c, 0, c, c),
                    Rect::new(0, h - c, c, c),
                    Rect::new(w - c, h - c, c, c),
                ]);
                interior = interior.subtract(&corners);
            }
            interior.translate(image_dst.0, image_dst.1);
            let simple = reg_tgt.intersect(&interior);
            let full = reg_tgt.subtract(&interior);
            if !full.is_empty() {
                self.compose_rects(img, image_dst, mask, mask_offset, full.rects(), false);
            }
            if !simple.is_empty() {
                self.compose_rects(img, image_dst, None, mask_offset, simple.rects(), true);
            }
            return;
        }
        let rects = reg_tgt.rects();
        let nrects = rects.len();
        let mut coord = std::mem::take(&mut self.coord_buf);
        let mut indices = std::mem::take(&mut self.index_buf);
        x_rect_to_coords(rects, image_dst, img.height, img.height, self.height, img.y_inverted, &mut coord, &mut indices);
        if lerp {
            // NOTE: the C loop bound is 16, not nrects*16: only the first rect is rescaled
            // (`gl_common.c:578-583`). Reproduced deliberately; see NOTES.md.
            let mut i = 2;
            while i < 16 {
                coord[i] = lerp_range(0, mask_offset.0, 0, img.width, coord[i]);
                coord[i + 1] = lerp_range(0, mask_offset.1, 0, img.height, coord[i + 1]);
                i += 4;
            }
        }
        self.gl_compose_inner(img, mask, mask_offset, &coord, &indices, nrects);
        self.coord_buf = coord;
        self.index_buf = indices;
    }

    /// Draw `rects` of `img` unstretched, with the full window program or the interior one.
    fn compose_rects(&mut self, img: &Image, image_dst: (i32, i32), mask: Option<&Image>, mask_offset: (i32, i32), rects: &[Rect], simple: bool) {
        let nrects = rects.len();
        let mut coord = std::mem::take(&mut self.coord_buf);
        let mut indices = std::mem::take(&mut self.index_buf);
        x_rect_to_coords(rects, image_dst, img.height, img.height, self.height, img.y_inverted, &mut coord, &mut indices);
        if simple {
            self.gl_compose_simple(img, &coord, &indices, nrects);
        } else {
            self.gl_compose_inner(img, mask, mask_offset, &coord, &indices, nrects);
        }
        self.coord_buf = coord;
        self.index_buf = indices;
    }

    /// `_gl_compose` with the interior program: texel × opacity, nothing else.
    fn gl_compose_simple(&mut self, img: &Image, coord: &[i32], indices: &[u32], nrects: usize) {
        let s = &self.simple_shader;
        // SAFETY: context current; all objects belong to this context.
        unsafe {
            let gl = &self.gl;
            gl.use_program(Some(s.prog));
            gl.uniform_1_f32(s.opacity.as_ref(), img.opacity as f32);
            gl.uniform_1_i32(s.tex.as_ref(), 0);
            if self.profile == Profile::Compat21 {
                gl.uniform_2_f32(s.uv_scale.as_ref(), 1.0 / img.width as f32, 1.0 / img.height as f32);
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(img.texture));
            self.geom.bind_for_upload(gl);
        }
        self.upload_i32(glow::ARRAY_BUFFER, &coord[..nrects * 16]);
        self.upload_u32(glow::ELEMENT_ARRAY_BUFFER, &indices[..nrects * 6]);
        unsafe {
            let gl = &self.gl;
            Geometry::set_layout(gl, true);
            gl.bind_framebuffer(self.fb_target, Some(self.back_fbo));
            gl.draw_elements(glow::TRIANGLES, (nrects * 6) as i32, glow::UNSIGNED_INT, 0);
            self.geom.unbind(gl, true);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(self.fb_target, None);
            gl.draw_buffer(glow::BACK);
            gl.use_program(None);
            self.check("compose_simple");
        }
    }

    /// `_gl_compose` (`gl_common.c:351-482`).
    fn gl_compose_inner(
        &mut self,
        img: &Image,
        mask: Option<&Image>,
        mask_offset: (i32, i32),
        coord: &[i32],
        indices: &[u32],
        nrects: usize,
    ) {
        let mask_texture = mask.map(|m| m.texture).unwrap_or(self.default_mask_texture);
        let s = &self.win_shader;
        // SAFETY: context current; all objects belong to this context.
        unsafe {
            let gl = &self.gl;
            gl.use_program(Some(s.prog));
            gl.uniform_1_f32(s.opacity.as_ref(), img.opacity as f32);
            gl.uniform_1_i32(s.invert_color.as_ref(), img.color_inverted as i32);
            gl.uniform_1_i32(s.tex.as_ref(), 0);
            gl.uniform_1_f32(s.dim.as_ref(), img.dim as f32);
            gl.uniform_1_i32(s.brightness.as_ref(), 1);
            gl.uniform_1_f32(s.max_brightness.as_ref(), img.max_brightness as f32);
            gl.uniform_1_f32(s.corner_radius.as_ref(), img.corner_radius as f32);
            let mut border_width = img.border_width as f32;
            if border_width > img.corner_radius as f32 {
                border_width = 0.0;
            }
            gl.uniform_1_f32(s.border_width.as_ref(), border_width);
            gl.uniform_1_i32(s.mask_tex.as_ref(), 2);
            gl.uniform_2_f32(s.mask_offset.as_ref(), mask_offset.0 as f32, mask_offset.1 as f32);
            match mask {
                Some(m) => {
                    gl.uniform_1_i32(s.mask_inverted.as_ref(), m.color_inverted as i32);
                    gl.uniform_1_f32(s.mask_corner_radius.as_ref(), m.corner_radius as f32);
                }
                None => {
                    gl.uniform_1_i32(s.mask_inverted.as_ref(), 0);
                    gl.uniform_1_f32(s.mask_corner_radius.as_ref(), 0.0);
                }
            }
            if self.profile == Profile::Compat21 {
                gl.uniform_2_f32(s.tex_size.as_ref(), img.width as f32, img.height as f32);
                gl.uniform_2_f32(s.uv_scale.as_ref(), 1.0 / img.width as f32, 1.0 / img.height as f32);
                set_mask_geometry(gl, s.mask_size.as_ref(), s.mask_has_border.as_ref(), mask);
            }
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(mask_texture));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, self.black_texture);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(img.texture));

            self.geom.bind_for_upload(gl);
        }
        self.upload_i32(glow::ARRAY_BUFFER, &coord[..nrects * 16]);
        self.upload_u32(glow::ELEMENT_ARRAY_BUFFER, &indices[..nrects * 6]);
        unsafe {
            let gl = &self.gl;
            Geometry::set_layout(gl, true);
            gl.bind_framebuffer(self.fb_target, Some(self.back_fbo));
            gl.draw_elements(glow::TRIANGLES, (nrects * 6) as i32, glow::UNSIGNED_INT, 0);

            self.geom.unbind(gl, true);
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(self.fb_target, None);
            gl.draw_buffer(glow::BACK);
            gl.use_program(None);
            self.check("compose");
        }
    }

    /// `gl_fill` → `_gl_fill(back_fbo, height, y_inverted=true)` (`gl_common.c:647-712`).
    pub fn fill(&mut self, color: [f32; 4], clip: &Region) {
        let (fbo, h) = (self.back_fbo, self.height);
        self.fill_into(fbo, h, true, color, clip);
    }

    /// `_gl_fill`
    pub fn fill_into(&mut self, target: glow::Framebuffer, height: i32, y_inverted: bool, color: [f32; 4], clip: &Region) {
        let rects = clip.rects();
        if rects.is_empty() {
            return;
        }
        let nrects = rects.len();
        let mut coord = std::mem::take(&mut self.coord_buf);
        let mut indices = std::mem::take(&mut self.index_buf);
        coord.clear();
        indices.clear();
        let h = height;
        for (i, r) in rects.iter().enumerate() {
            let (y1, y2) = if y_inverted { (h - r.y2, h - r.y1) } else { (r.y1, r.y2) };
            coord.extend_from_slice(&[r.x1, y1, r.x2, y1, r.x2, y2, r.x1, y2]);
            let u = (i * 4) as u32;
            indices.extend_from_slice(&[u, u + 1, u + 2, u + 2, u + 3, u]);
        }
        unsafe {
            let gl = &self.gl;
            gl.use_program(Some(self.fill_prog));
            gl.uniform_4_f32(self.fill_color_loc.as_ref(), color[0], color[1], color[2], color[3]);
            self.geom.bind_for_upload(gl);
        }
        self.upload_i32(glow::ARRAY_BUFFER, &coord);
        self.upload_u32(glow::ELEMENT_ARRAY_BUFFER, &indices);
        unsafe {
            let gl = &self.gl;
            Geometry::set_layout(gl, false);
            gl.bind_framebuffer(self.fb_target, Some(target));
            gl.draw_elements(glow::TRIANGLES, (nrects * 6) as i32, glow::UNSIGNED_INT, 0);
            gl.bind_framebuffer(self.fb_target, None);
            self.geom.unbind(gl, false);
            gl.use_program(None);
            self.check("fill");
        }
        self.coord_buf = coord;
        self.index_buf = indices;
    }

    /// `glx_present` = `gl_present` + `glXSwapBuffers`, then a fence instead of the C's
    /// `glFinish` (non-NVIDIA). The C blocks here until the GPU has drained, which on a shared
    /// GPU means waiting behind every other client's work with the event loop stalled; the
    /// fence keeps the same "never more than one frame queued" rule (`wait_previous_frame`)
    /// without the stall.
    pub fn present(&mut self, region: &Region) {
        let rects = region.rects();
        if !rects.is_empty() {
            let nrects = rects.len();
            let mut coord = std::mem::take(&mut self.coord_buf);
            let mut indices = std::mem::take(&mut self.index_buf);
            coord.clear();
            indices.clear();
            let h = self.height;
            for (i, r) in rects.iter().enumerate() {
                coord.extend_from_slice(&[r.x1, h - r.y2, r.x2, h - r.y2, r.x2, h - r.y1, r.x1, h - r.y1]);
                let u = (i * 4) as u32;
                indices.extend_from_slice(&[u, u + 1, u + 2, u + 2, u + 3, u]);
            }
            unsafe {
                let gl = &self.gl;
                gl.use_program(Some(self.present_prog));
                gl.bind_texture(glow::TEXTURE_2D, Some(self.back_texture));
                if self.profile == Profile::Compat21 {
                    // The 330 shader texelFetches the back texture; texture2D must not filter.
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                }
                self.geom.bind_for_upload(gl);
            }
            self.upload_i32(glow::ARRAY_BUFFER, &coord);
            self.upload_u32(glow::ELEMENT_ARRAY_BUFFER, &indices);
            unsafe {
                let gl = &self.gl;
                Geometry::set_layout(gl, false);
                gl.draw_elements(glow::TRIANGLES, (nrects * 6) as i32, glow::UNSIGNED_INT, 0);
                self.geom.unbind(gl, false);
                if self.profile == Profile::Compat21 {
                    // back to LINEAR: the blur's first downsample pass relies on bilinear taps
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                }
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.use_program(None);
            }
            self.coord_buf = coord;
            self.index_buf = indices;
        }
        self.end_frame_timer();
        // SAFETY: valid dpy/drawable, context current.
        unsafe {
            ffi::glXSwapBuffers(self.dpy, self.target as ffi::GLXDrawable);
            if self.is_nvidia {
                return;
            }
            if self.has_sync {
                if let Some(old) = self.fence.take() {
                    self.gl.delete_sync(old);
                }
                match self.gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) {
                    Ok(f) => {
                        self.fence = Some(f);
                        self.gl.flush();
                    }
                    Err(_) => self.gl.finish(),
                }
            } else {
                self.gl.finish();
            }
        }
    }

    pub fn destroy(mut self) {
        // SAFETY: nothing else references the context.
        unsafe {
            if let Some(f) = self.fence.take() {
                self.gl.delete_sync(f);
            }
            if let Some(q) = self.timer_queries.take() {
                for q in q {
                    self.gl.delete_query(q);
                }
            }
            if let Some(b) = self.blur_ctx.take() {
                b.destroy(&self.gl);
            }
            self.gl.delete_program(self.win_shader.prog);
            self.gl.delete_program(self.simple_shader.prog);
            self.gl.delete_program(self.fill_prog);
            self.gl.delete_program(self.present_prog);
            self.gl.delete_framebuffer(self.back_fbo);
            self.gl.delete_texture(self.back_texture);
            self.gl.delete_texture(self.default_mask_texture);
            if let Some(t) = self.black_texture {
                self.gl.delete_texture(t);
            }
            self.geom.destroy(&self.gl);
            ffi::glXMakeCurrent(self.dpy, 0, std::ptr::null_mut());
            ffi::glXDestroyContext(self.dpy, self.ctx);
        }
        let _ = (self.back_format, self.projection);
    }
}

/// `lerp_range` (`src/utils.h:144-148`) with a division-by-zero guard (the C would trap).
fn lerp_range(a: i32, b: i32, c: i32, d: i32, value: i32) -> i32 {
    if b == a {
        return c;
    }
    (d - c) * (value - a) / (b - a) + c
}

/// `x_rect_to_coords` (`gl_common.c:484-546`), verbatim semantics.
#[allow(clippy::too_many_arguments)]
pub(super) fn x_rect_to_coords(
    rects: &[Rect],
    image_dst: (i32, i32),
    extent_height: i32,
    texture_height: i32,
    root_height: i32,
    y_inverted: bool,
    coord: &mut Vec<i32>,
    indices: &mut Vec<u32>,
) {
    coord.clear();
    indices.clear();
    let dst_x = image_dst.0;
    let dst_y = root_height - image_dst.1 - extent_height;
    for (i, r) in rects.iter().enumerate() {
        let cy1 = root_height - r.y1;
        let cy2 = root_height - r.y2;
        let tx1 = r.x1 - dst_x;
        let mut ty1 = cy2 - dst_y;
        let tx2 = tx1 + (r.x2 - r.x1);
        let mut ty2 = ty1 + (cy1 - cy2);
        if y_inverted {
            ty1 = texture_height - ty1;
            ty2 = texture_height - ty2;
        }
        let (vx1, vy1, vx2, vy2) = (r.x1, cy2, r.x2, cy1);
        coord.extend_from_slice(&[vx1, vy1, tx1, ty1, vx2, vy1, tx2, ty1, vx2, vy2, tx2, ty2, vx1, vy2, tx1, ty2]);
        let u = (i * 4) as u32;
        indices.extend_from_slice(&[u, u + 1, u + 2, u + 2, u + 3, u]);
    }
}

/// Attribute bindings of the GLSL 1.20 window/blur vertex shader (`layout(location)` in 330).
pub(super) const WIN_ATTRIBS: &[(u32, &str)] =
    &[(shaders_compat::ATTRIB_COORD, "coord"), (shaders_compat::ATTRIB_TEXCOORD, "in_texcoord")];

/// (internal format, format) of mask textures: single-channel on 3.3, RGBA on the fallback
/// (GL 2.1 has no `GL_RED`, and rendering into a luminance attachment is not guaranteed).
pub(super) fn mask_format(profile: Profile) -> (u32, u32) {
    match profile {
        Profile::Core33 => (glow::RED, glow::RED),
        Profile::Compat21 => (glow::RGBA, glow::RGBA),
    }
}

/// Compat21 uniforms that replace `textureSize(mask_tex)` and `GL_CLAMP_TO_BORDER`. Masks
/// only ever come from `make_mask` (bordered); `None` is the 1×1 default mask.
pub(super) unsafe fn set_mask_geometry(
    gl: &glow::Context,
    mask_size: Option<&glow::UniformLocation>,
    mask_has_border: Option<&glow::UniformLocation>,
    mask: Option<&Image>,
) {
    match mask {
        Some(m) => {
            gl.uniform_2_f32(mask_size, m.width as f32, m.height as f32);
            gl.uniform_1_i32(mask_has_border, 1);
        }
        None => {
            gl.uniform_2_f32(mask_size, 1.0, 1.0);
            gl.uniform_1_i32(mask_has_border, 0);
        }
    }
}

/// `gl_new_texture(GL_TEXTURE_2D)`: NEAREST / REPEAT. The fallback clamps instead: nothing
/// samples outside the texture, and NPOT textures with REPEAT are a software path on
/// GMA/R300/Mali-class hardware.
pub(super) unsafe fn new_texture(gl: &glow::Context, profile: Profile) -> Result<glow::Texture, GlError> {
    let t = gl.create_texture().map_err(GlError)?;
    let wrap = match profile {
        Profile::Core33 => glow::REPEAT,
        Profile::Compat21 => glow::CLAMP_TO_EDGE,
    };
    gl.bind_texture(glow::TEXTURE_2D, Some(t));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, wrap as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, wrap as i32);
    gl.bind_texture(glow::TEXTURE_2D, None);
    Ok(t)
}

/// `gl_create_program_from_strv`: each string is its own shader object, all linked together.
/// `attribs` are bound before linking (the GLSL 1.20 replacement for `layout(location)`).
pub(super) unsafe fn create_program(
    gl: &glow::Context,
    verts: &[&str],
    frags: &[&str],
    attribs: &[(u32, &str)],
) -> Result<glow::Program, GlError> {
    let prog = gl.create_program().map_err(GlError)?;
    let mut shaders = Vec::new();
    for (ty, srcs) in [(glow::VERTEX_SHADER, verts), (glow::FRAGMENT_SHADER, frags)] {
        for src in srcs.iter() {
            let sh = gl.create_shader(ty).map_err(GlError)?;
            gl.shader_source(sh, src);
            gl.compile_shader(sh);
            if !gl.get_shader_compile_status(sh) {
                return Err(GlError(format!("shader compile failed: {}\n{}", gl.get_shader_info_log(sh), src)));
            }
            gl.attach_shader(prog, sh);
            shaders.push(sh);
        }
    }
    for (loc, name) in attribs {
        gl.bind_attrib_location(prog, *loc, name);
    }
    gl.link_program(prog);
    if !gl.get_program_link_status(prog) {
        return Err(GlError(format!("program link failed: {}", gl.get_program_info_log(prog))));
    }
    for sh in shaders {
        gl.detach_shader(prog, sh);
        gl.delete_shader(sh);
    }
    Ok(prog)
}

impl Renderer {
    /// Per-frame `glGetError` sweep, only with `JOTACOMP_GL_DEBUG=1`: on threaded drivers
    /// (`mesa_glthread`, NVIDIA) every `glGetError` is a full pipeline sync.
    pub(super) fn check(&self, what: &str) {
        if self.debug_gl {
            // SAFETY: context current.
            unsafe { check_err(&self.gl, what) }
        }
    }
}

pub(super) unsafe fn check_err(gl: &glow::Context, what: &str) {
    loop {
        let e = gl.get_error();
        if e == glow::NO_ERROR {
            break;
        }
        log::error!("GL error in {what}: {e:#x}");
    }
}
