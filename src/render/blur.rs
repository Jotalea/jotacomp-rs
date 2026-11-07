// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/backend/gl/blur.c (no header; repository default), src/backend/backend_common.c (MPL-2.0).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! Dual-Kawase blur: a port of `src/backend/gl/blur.c` for `BLUR_METHOD_DUAL_KAWASE`, and
//! `gl_make_mask` (`gl_common.c:714-746`). Parameters for strength 16 come from
//! `generate_dual_kawase_params` (`backend_common.c:396-454`): 5 iterations, offset 4.5,
//! expand 321 (`config.rs`).

use super::{
    check_err, create_program, mask_format, new_texture, set_mask_geometry, shaders_compat, x_rect_to_coords, Geometry, GlError,
    Image, Profile, Renderer, WIN_ATTRIBS,
};
use crate::config;
use crate::region::Region;
use glow::HasContext;

const GL_BGRA: u32 = 0x80E1;

struct BlurPass {
    prog: glow::Program,
    pixel_norm: Option<glow::UniformLocation>,
    texorig: Option<glow::UniformLocation>,
    scale: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    mask_tex: Option<glow::UniformLocation>,
    mask_offset: Option<glow::UniformLocation>,
    mask_inverted: Option<glow::UniformLocation>,
    mask_corner_radius: Option<glow::UniformLocation>,
    // Compat21 only
    uv_scale: Option<glow::UniformLocation>,
    mask_size: Option<glow::UniformLocation>,
    mask_has_border: Option<glow::UniformLocation>,
}

pub struct BlurContext {
    down: BlurPass,
    up: BlurPass,
    pub(super) textures: Vec<glow::Texture>,
    fbos: Vec<glow::Framebuffer>,
    sizes: Vec<(i32, i32)>,
    fb_width: i32,
    fb_height: i32,
    pub resize_width: i32,
    pub resize_height: i32,
    /// [0]: the blur region; [1]: the region expanded by `resize_*` (the down/up passes)
    geom: [Geometry; 2],
}

/// A window's cached dual-Kawase result in window-local coordinates (`y_inverted`, like a
/// mask). The C blurs straight into the back buffer over the whole paint region every frame,
/// which with partial repaints means reading pixels beyond the paint region that already
/// hold the previous frame's final composite (the window itself leaks into its own blur).
/// With the cache, `blur_into` recomputes only the part whose inputs are inside the freshly
/// painted region and `compose` draws the rest from the cache.
pub struct BlurTarget {
    pub img: Image,
    fbo: glow::Framebuffer,
}

// `FRAG_SHADER_DOWN` / `FRAG_SHADER_UP` (`blur.c:694-709`, `750-771`) with `%.7g` of the
// offset substituted; `4.5` prints as `4.5`.
fn frag_down(offset: f32) -> String {
    format!(
        "#version 330
uniform sampler2D tex_src;
uniform float scale = 1.0;
uniform vec2 pixel_norm;
in vec2 texcoord;
out vec4 out_color;
void main() {{
	vec2 offset = {off} * pixel_norm;
	vec2 uv = texcoord * pixel_norm * (2.0 / scale);
	vec4 sum = texture2D(tex_src, uv) * 4.0;
	sum += texture2D(tex_src, uv - vec2(0.5, 0.5) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, 0.5) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, -0.5) * offset);
	sum += texture2D(tex_src, uv - vec2(0.5, -0.5) * offset);
	out_color = sum / 8.0;
}}
",
        off = fmt_g7(offset)
    )
}

fn frag_up(offset: f32) -> String {
    format!(
        "#version 330
uniform sampler2D tex_src;
uniform float scale = 1.0;
uniform vec2 pixel_norm;
uniform float opacity;
in vec2 texcoord;
out vec4 out_color;
float mask_factor();
void main() {{
	vec2 offset = {off} * pixel_norm;
	vec2 uv = texcoord * pixel_norm / (2 * scale);
	vec4 sum = texture2D(tex_src, uv + vec2(-1.0, 0.0) * offset);
	sum += texture2D(tex_src, uv + vec2(-0.5, 0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(0.0, 1.0) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, 0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(1.0, 0.0) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, -0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(0.0, -1.0) * offset);
	sum += texture2D(tex_src, uv + vec2(-0.5, -0.5) * offset) * 2.0;
	out_color = sum / 12.0 * opacity * mask_factor();
}}
",
        off = fmt_g7(offset)
    )
}

/// C `%.7g` for the values we use (4.5 → "4.5").
fn fmt_g7(v: f32) -> String {
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.to_string() }
}

impl BlurContext {
    /// `gl_create_blur_context` + `gl_create_dual_kawase_blur_context`
    pub unsafe fn new(gl: &glow::Context, profile: Profile, projection: &[f32; 16]) -> Result<BlurContext, GlError> {
        let (iterations, expand) = config::blur_params(profile == Profile::Compat21);
        let iterations = iterations as usize;
        let (down_prog, up_prog) = match profile {
            Profile::Core33 => {
                let down_prog = create_program(gl, &[super::shaders::VERTEX_SHADER], &[&frag_down(config::BLUR_OFFSET)], &[])?;
                gl.bind_frag_data_location(down_prog, 0, "out_color");
                let up_prog = create_program(
                    gl,
                    &[super::shaders::VERTEX_SHADER],
                    &[&frag_up(config::BLUR_OFFSET), super::shaders::MASKING_GLSL],
                    &[],
                )?;
                gl.bind_frag_data_location(up_prog, 0, "out_color");
                (down_prog, up_prog)
            }
            Profile::Compat21 => {
                let off = fmt_g7(config::BLUR_OFFSET);
                let down_prog =
                    create_program(gl, &[shaders_compat::VERTEX_SHADER], &[&shaders_compat::frag_down(&off)], WIN_ATTRIBS)?;
                let up_prog = create_program(
                    gl,
                    &[shaders_compat::VERTEX_SHADER],
                    &[&shaders_compat::frag_up(&off), shaders_compat::MASKING_GLSL],
                    WIN_ATTRIBS,
                )?;
                (down_prog, up_prog)
            }
        };
        let mk = |prog: glow::Program| BlurPass {
            prog,
            pixel_norm: gl.get_uniform_location(prog, "pixel_norm"),
            texorig: gl.get_uniform_location(prog, "texorig"),
            scale: gl.get_uniform_location(prog, "scale"),
            opacity: gl.get_uniform_location(prog, "opacity"),
            mask_tex: gl.get_uniform_location(prog, "mask_tex"),
            mask_offset: gl.get_uniform_location(prog, "mask_offset"),
            mask_inverted: gl.get_uniform_location(prog, "mask_inverted"),
            mask_corner_radius: gl.get_uniform_location(prog, "mask_corner_radius"),
            uv_scale: gl.get_uniform_location(prog, "uv_scale"),
            mask_size: gl.get_uniform_location(prog, "mask_size"),
            mask_has_border: gl.get_uniform_location(prog, "mask_has_border"),
        };
        let down = mk(down_prog);
        let up = mk(up_prog);
        for p in [&down, &up] {
            gl.use_program(Some(p.prog));
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p.prog, "projection").as_ref(), false, projection);
            gl.use_program(None);
        }
        let mut textures = Vec::new();
        let mut fbos = Vec::new();
        for _ in 0..iterations {
            let t = gl.create_texture().map_err(GlError)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            textures.push(t);
            fbos.push(gl.create_framebuffer().map_err(GlError)?);
        }
        gl.bind_texture(glow::TEXTURE_2D, None);
        let geom = [Geometry::new(gl, profile)?, Geometry::new(gl, profile)?];
        check_err(gl, "blur context");
        Ok(BlurContext {
            down,
            up,
            textures,
            fbos,
            sizes: vec![(0, 0); iterations],
            fb_width: 0,
            fb_height: 0,
            resize_width: expand.0,
            resize_height: expand.1,
            geom,
        })
    }

    pub unsafe fn destroy(self, gl: &glow::Context) {
        gl.delete_program(self.down.prog);
        gl.delete_program(self.up.prog);
        for t in self.textures {
            gl.delete_texture(t);
        }
        for f in self.fbos {
            gl.delete_framebuffer(f);
        }
        for g in self.geom {
            g.destroy(gl);
        }
    }
}

impl Renderer {
    /// `gl_make_mask`: a GL_RED texture of `w×h`, white inside `reg` (window-local coords).
    pub fn make_mask(&mut self, w: i32, h: i32, reg: &Region) -> Result<Image, GlError> {
        // SAFETY: context current.
        unsafe {
            let gl = &self.gl;
            let texture = new_texture(gl, self.profile)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            if self.profile == Profile::Core33 {
                // the fallback keeps CLAMP_TO_EDGE and emulates the border in `mask_factor()`
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_BORDER as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_BORDER as i32);
            }
            let (ifmt, fmt) = mask_format(self.profile);
            gl.tex_image_2d(glow::TEXTURE_2D, 0, ifmt as i32, w, h, 0, fmt, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.bind_texture(glow::TEXTURE_2D, None);
            let fbo = gl.create_framebuffer().map_err(GlError)?;
            gl.blend_func(glow::ONE, glow::ZERO);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(self.fb_target, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            gl.draw_buffer(glow::COLOR_ATTACHMENT0);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            self.fill_into(fbo, h, false, [1.0, 1.0, 1.0, 1.0], reg);
            let gl = &self.gl;
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_framebuffer(self.fb_target, None);
            gl.delete_framebuffer(fbo);
            self.check("make_mask");
            Ok(Image {
                texture,
                width: w,
                height: h,
                y_inverted: true,
                has_alpha: false,
                glxpixmap: 0,
                pixmap: 0,
                owned: false,
                opacity: 1.0,
                dim: 0.0,
                color_inverted: false,
                corner_radius: 0.0,
                border_width: 0,
                max_brightness: 1.0,
            })
        }
    }

    /// Allocate a `BlurTarget` of `w × h` for a window.
    pub fn new_blur_target(&mut self, w: i32, h: i32) -> Result<BlurTarget, GlError> {
        // SAFETY: context current.
        unsafe {
            let gl = &self.gl;
            let texture = new_texture(gl, self.profile)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, GL_BGRA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.bind_texture(glow::TEXTURE_2D, None);
            let fbo = gl.create_framebuffer().map_err(GlError)?;
            gl.bind_framebuffer(self.fb_target, Some(fbo));
            gl.framebuffer_texture_2d(self.fb_target, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let ok = gl.check_framebuffer_status(self.fb_target) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_framebuffer(self.fb_target, None);
            if !ok {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
                return Err(GlError(format!("blur target framebuffer incomplete ({w}×{h})")));
            }
            self.check("new_blur_target");
            Ok(BlurTarget {
                img: Image {
                    texture,
                    width: w,
                    height: h,
                    y_inverted: true,
                    has_alpha: true,
                    glxpixmap: 0,
                    pixmap: 0,
                    owned: false,
                    opacity: 1.0,
                    dim: 0.0,
                    color_inverted: false,
                    corner_radius: 0.0,
                    border_width: 0,
                    max_brightness: 1.0,
                },
                fbo,
            })
        }
    }

    pub fn release_blur_target(&mut self, t: BlurTarget) {
        // SAFETY: the FBO belongs to this context.
        unsafe { self.gl.delete_framebuffer(t.fbo) };
        self.release_image(t.img);
    }

    /// `gl_blur` → `gl_blur_impl`, source = back texture, with the final up pass written into
    /// `target` (window-local coordinates, origin `origin`) instead of the back buffer, at
    /// opacity 1 and without a mask: opacity and mask are applied when the target is
    /// composed. `reg_out` is the screen region to recompute; the down passes read it
    /// expanded by `resize_*`.
    pub fn blur_into(&mut self, target: &BlurTarget, origin: (i32, i32), reg_out: &Region) {
        if self.blur_ctx.as_ref().map_or(true, |c| c.textures.is_empty()) {
            return;
        }
        let (fb_w, fb_h) = (self.width, self.height);
        // SAFETY: context current; all objects belong to it.
        unsafe {
            let gl = &self.gl;
            let ctx = self.blur_ctx.as_mut().unwrap();
            if fb_w != ctx.fb_width || fb_h != ctx.fb_height {
                ctx.fb_width = fb_w;
                ctx.fb_height = fb_h;
                for i in 0..ctx.textures.len() {
                    let w = 1 + ((fb_w - 1) >> (i + 1));
                    let h = 1 + ((fb_h - 1) >> (i + 1));
                    ctx.sizes[i] = (w, h);
                    gl.bind_texture(glow::TEXTURE_2D, Some(ctx.textures[i]));
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, GL_BGRA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                    gl.bind_framebuffer(self.fb_target, Some(ctx.fbos[i]));
                    gl.framebuffer_texture_2d(self.fb_target, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(ctx.textures[i]), 0);
                    if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                        log::error!("blur framebuffer incomplete");
                        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                        return;
                    }
                }
                gl.bind_framebuffer(self.fb_target, None);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }
        let ctx = self.blur_ctx.as_ref().unwrap();
        let reg_blur_resized = reg_out.resized(ctx.resize_width, ctx.resize_height);
        let extent_resized = reg_blur_resized.extents();
        let rects = reg_out.rects();
        let rects_resized = reg_blur_resized.rects();
        if rects.is_empty() || rects_resized.is_empty() {
            return;
        }
        let extent_height = extent_resized.y2 - extent_resized.y1;
        // geom[1]: the expanded region in screen space, for the down passes and the
        // intermediate up passes (`x_rect_to_coords` as in the C)
        let mut coord_r = std::mem::take(&mut self.coord_buf);
        let mut indices_r = std::mem::take(&mut self.index_buf);
        x_rect_to_coords(rects_resized, (extent_resized.x1, extent_resized.y1), extent_height, fb_h, fb_h, false, &mut coord_r, &mut indices_r);
        // geom[0]: `reg_out` with positions in window-local, top-down coordinates (the
        // target is `y_inverted`, like `make_mask`'s) and absolute GL screen coordinates as
        // texture coordinates (`texorig` is 0 for this pass)
        let mut coord_l: Vec<i32> = Vec::with_capacity(rects.len() * 16);
        let mut indices_l: Vec<u32> = Vec::with_capacity(rects.len() * 6);
        let (ox, oy) = origin;
        for (i, r) in rects.iter().enumerate() {
            let (cy1, cy2) = (fb_h - r.y1, fb_h - r.y2);
            let (lx1, ly1, lx2, ly2) = (r.x1 - ox, r.y1 - oy, r.x2 - ox, r.y2 - oy);
            coord_l.extend_from_slice(&[lx1, ly1, r.x1, cy1, lx2, ly1, r.x2, cy1, lx2, ly2, r.x2, cy2, lx1, ly2, r.x1, cy2]);
            let u = (i * 4) as u32;
            indices_l.extend_from_slice(&[u, u + 1, u + 2, u + 2, u + 3, u]);
        }
        let nelems = [indices_l.len() as i32, indices_r.len() as i32];

        let geom = ctx.geom;
        unsafe {
            let gl = &self.gl;
            for (g, (c, ix)) in [(geom[0], (&coord_l, &indices_l)), (geom[1], (&coord_r, &indices_r))] {
                g.bind_for_upload(gl);
                let bytes: Vec<u8> = c.iter().flat_map(|v| v.to_ne_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STREAM_DRAW);
                let bytes: Vec<u8> = ix.iter().flat_map(|v| v.to_ne_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &bytes, glow::STREAM_DRAW);
                Geometry::set_layout(gl, true);
            }
        }
        self.coord_buf = coord_r;
        self.index_buf = indices_r;

        // gl_dual_kawase_blur
        let ctx = self.blur_ctx.as_ref().unwrap();
        let dst_y_fb_coord = fb_h - extent_resized.y2;
        let iterations = ctx.textures.len();
        let compat = self.profile == Profile::Compat21;
        unsafe {
            let gl = &self.gl;
            let mut scale_factor: i32 = 1;
            let down = &ctx.down;
            gl.use_program(Some(down.prog));
            gl.uniform_2_f32(down.texorig.as_ref(), extent_resized.x1 as f32, dst_y_fb_coord as f32);
            if compat {
                set_mask_geometry(gl, down.mask_size.as_ref(), down.mask_has_border.as_ref(), None);
            }
            for i in 0..iterations {
                scale_factor <<= 1;
                let (src, (tw, th)) = if i == 0 { (self.back_texture, (fb_w, fb_h)) } else { (ctx.textures[i - 1], ctx.sizes[i - 1]) };
                gl.bind_texture(glow::TEXTURE_2D, Some(src));
                geom[1].bind_for_draw(gl, true);
                gl.bind_framebuffer(self.fb_target, Some(ctx.fbos[i]));
                gl.draw_buffer(glow::COLOR_ATTACHMENT0);
                gl.uniform_1_f32(down.scale.as_ref(), scale_factor as f32);
                gl.uniform_2_f32(down.pixel_norm.as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                if compat {
                    // `uv = texcoord * pixel_norm * (2.0 / scale)` of the 330 fragment shader
                    let k = 2.0 / scale_factor as f32;
                    gl.uniform_2_f32(down.uv_scale.as_ref(), k / tw as f32, k / th as f32);
                }
                gl.draw_elements(glow::TRIANGLES, nelems[1], glow::UNSIGNED_INT, 0);
            }
            let up = &ctx.up;
            gl.use_program(Some(up.prog));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.default_mask_texture));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(up.mask_tex.as_ref(), 1);
            gl.uniform_2_f32(up.mask_offset.as_ref(), 0.0, 0.0);
            gl.uniform_1_i32(up.mask_inverted.as_ref(), 0);
            gl.uniform_1_f32(up.mask_corner_radius.as_ref(), 0.0);
            gl.uniform_1_f32(up.opacity.as_ref(), 1.0);
            if compat {
                set_mask_geometry(gl, up.mask_size.as_ref(), up.mask_has_border.as_ref(), None);
            }
            for i in (0..iterations).rev() {
                scale_factor >>= 1;
                let src = ctx.textures[i];
                let (tw, th) = ctx.sizes[i];
                gl.bind_texture(glow::TEXTURE_2D, Some(src));
                let n;
                let g;
                if i > 0 {
                    g = geom[1];
                    n = nelems[1];
                    gl.uniform_2_f32(up.texorig.as_ref(), extent_resized.x1 as f32, dst_y_fb_coord as f32);
                    gl.bind_framebuffer(self.fb_target, Some(ctx.fbos[i - 1]));
                } else {
                    g = geom[0];
                    n = nelems[0];
                    gl.uniform_2_f32(up.texorig.as_ref(), 0.0, 0.0);
                    gl.bind_framebuffer(self.fb_target, Some(target.fbo));
                    // raw values into the cache; the window's opacity is applied at compose
                    gl.blend_func(glow::ONE, glow::ZERO);
                }
                gl.draw_buffer(glow::COLOR_ATTACHMENT0);
                g.bind_for_draw(gl, true);
                gl.uniform_1_f32(up.scale.as_ref(), scale_factor as f32);
                gl.uniform_2_f32(up.pixel_norm.as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                if compat {
                    // `uv = texcoord * pixel_norm / (2 * scale)` of the 330 fragment shader
                    let k = 1.0 / (2.0 * scale_factor as f32);
                    gl.uniform_2_f32(up.uv_scale.as_ref(), k / tw as f32, k / th as f32);
                }
                gl.draw_elements(glow::TRIANGLES, n, glow::UNSIGNED_INT, 0);
            }
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            geom[0].unbind(gl, true);
            gl.use_program(None);
            self.check("blur");
        }
    }
}
