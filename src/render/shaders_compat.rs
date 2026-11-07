// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/backend/gl/shaders.c (no header; repository default MIT AND MPL-2.0),
// rewritten for GLSL 1.20. Upstream copyright holders and the full derivation table are in NOTICE.

//! GLSL 1.20 versions of `shaders.rs` for the OpenGL 2.1 fallback (`Profile::Compat`).
//!
//! Every shader here computes the same pixels as its `#version 330` twin. What changed:
//! - `in`/`out` → `attribute`/`varying`; `layout(location)` → `glBindAttribLocation`
//!   (`ATTRIB_COORD`, `ATTRIB_TEXCOORD`); `out_color` → `gl_FragColor`.
//! - `texelFetch(tex, ivec2(texcoord), 0)` → `texture2D(tex, uv)` on a NEAREST texture, with
//!   `uv = texcoord / size`. At pixel centres `floor(uv * size) == floor(texcoord)`, so the same
//!   texel is fetched. `uv` is computed in the vertex shader from `uv_scale` because it is
//!   linear in `texcoord`; that keeps the fragment stage free of large-number arithmetic, which
//!   matters on GPUs whose fragment ALU is fp16 only (Mali-400/450).
//! - `textureSize()` → the `tex_size` / `mask_size` uniforms.
//! - `GL_CLAMP_TO_BORDER` (not available on GLES-class hardware) is emulated in
//!   `mask_factor()` for `mask_has_border` masks: outside `[0,1]` the sample is the default
//!   border colour, transparent black.
//! - `uniform float scale = 1.0;` has no initialiser (GLSL ES forbids them); the renderer sets
//!   it explicitly after linking.

pub const ATTRIB_COORD: u32 = 0;
pub const ATTRIB_TEXCOORD: u32 = 1;

/// `PRESENT_VERTEX_SHADER` + `DUMMY_FRAG`: blit the back texture 1:1.
pub const PRESENT_VERT: &str = "#version 120
uniform mat4 projection;
uniform vec2 tex_size;
attribute vec2 coord;
varying vec2 uv;
void main() {
	gl_Position = projection * vec4(coord, 0, 1);
	uv = coord / tex_size;
}
";

pub const DUMMY_FRAG: &str = "#version 120
uniform sampler2D tex;
varying vec2 uv;
void main() {
	gl_FragColor = texture2D(tex, uv);
}
";

pub const FILL_FRAG: &str = "#version 120
uniform vec4 color;
void main() {
	gl_FragColor = color;
}
";

pub const FILL_VERT: &str = "#version 120
attribute vec2 in_coord;
uniform mat4 projection;
void main() {
	gl_Position = projection * vec4(in_coord, 0, 1);
}
";

/// Shared by the window and blur programs.
pub const VERTEX_SHADER: &str = "#version 120
uniform mat4 projection;
uniform float scale;
uniform vec2 texorig;
uniform vec2 uv_scale;
uniform vec2 mask_offset;
uniform vec2 mask_size;
attribute vec2 coord;
attribute vec2 in_texcoord;
varying vec2 texcoord;
varying vec2 uv;
varying vec2 mask_uv;
void main() {
	gl_Position = projection * vec4(coord, 0, scale);
	texcoord = in_texcoord + texorig;
	uv = texcoord * uv_scale;
	mask_uv = (texcoord - mask_offset) / mask_size;
}
";

pub const MASKING_GLSL: &str = "#version 120
uniform sampler2D mask_tex;
uniform vec2 mask_offset;
uniform vec2 mask_size;
uniform float mask_corner_radius;
uniform bool mask_inverted;
uniform bool mask_has_border;
varying vec2 texcoord;
varying vec2 mask_uv;
float mask_rectangle_sdf(vec2 point, vec2 half_size) {
	vec2 d = abs(point) - half_size;
	return length(max(d, 0.0));
}
float mask_factor() {
	vec2 maskcoord = texcoord - mask_offset;
	vec4 mask = texture2D(mask_tex, mask_uv);
	if (mask_has_border &&
	    (any(lessThan(mask_uv, vec2(0.0))) || any(greaterThan(mask_uv, vec2(1.0))))) {
		mask = vec4(0.0);
	}
	if (mask_corner_radius != 0.0) {
		vec2 inner_size = mask_size - vec2(mask_corner_radius) * 2.0;
		float dist = mask_rectangle_sdf(maskcoord - mask_size / 2.0,
		    inner_size / 2.0) - mask_corner_radius;
		if (dist > 0.0) {
			mask.r *= (1.0 - clamp(dist, 0.0, 1.0));
		}
	}
	if (mask_inverted) {
		mask.rgb = 1.0 - mask.rgb;
	}
	return mask.r;
}
";

pub const WIN_SHADER_GLSL: &str = "#version 120
uniform float opacity;
uniform float dim;
uniform float corner_radius;
uniform float border_width;
uniform bool invert_color;
uniform vec2 tex_size;
varying vec2 texcoord;
uniform sampler2D tex;
uniform sampler2D brightness;
uniform float max_brightness;
float rectangle_sdf(vec2 point, vec2 half_size) {
	vec2 d = abs(point) - half_size;
	return length(max(d, 0.0));
}

vec4 default_post_processing(vec4 c) {
	vec4 border_color = texture2D(tex, vec2(0.0, 0.5));
	if (invert_color) {
		c = vec4(c.aaa - c.rgb, c.a);
		border_color = vec4(border_color.aaa - border_color.rgb, border_color.a);
	}
	c = vec4(c.rgb * (1.0 - dim), c.a) * opacity;
	border_color = vec4(border_color.rgb * (1.0 - dim), border_color.a) * opacity;

	vec3 rgb_brightness = texture2D(brightness, vec2(0.5, 0.5)).rgb;
	float brightness = rgb_brightness.r * 0.21 +
	                   rgb_brightness.g * 0.72 +
	                   rgb_brightness.b * 0.07;
	if (brightness > max_brightness) {
		c.rgb = c.rgb * (max_brightness / brightness);
		border_color.rgb = border_color.rgb * (max_brightness / brightness);
	}

	vec4 rim_color = mix(c, border_color, clamp(border_width, 0.0, 1.0));

	vec2 outer_size = tex_size;
	vec2 inner_size = outer_size - vec2(corner_radius) * 2.0;
	float rect_distance = rectangle_sdf(texcoord - outer_size / 2.0,
	    inner_size / 2.0) - corner_radius;
	if (rect_distance > 0.0) {
		c = (1.0 - clamp(rect_distance, 0.0, 1.0)) * rim_color;
	} else {
		float factor = clamp(rect_distance + border_width, 0.0, 1.0);
		c = (1.0 - factor) * c + factor * border_color;
	}

	return c;
}

vec4 window_shader();
float mask_factor();

void main() {
	gl_FragColor = window_shader() * mask_factor();
}
";

pub const WIN_SHADER_DEFAULT: &str = "#version 120
varying vec2 uv;
uniform sampler2D tex;
vec4 default_post_processing(vec4 c);
vec4 window_shader() {
	vec4 c = texture2D(tex, uv);
	return default_post_processing(c);
}
";

/// `frag_down` / `frag_up` of `blur.rs` for GLSL 1.20. `uv` arrives from the vertex shader as
/// `texcoord * pixel_norm * (2 / scale)` (down) or `texcoord * pixel_norm / (2 * scale)` (up):
/// the renderer folds those factors into `uv_scale`.
pub fn frag_down(offset: &str) -> String {
    format!(
        "#version 120
uniform sampler2D tex_src;
uniform vec2 pixel_norm;
varying vec2 uv;
void main() {{
	vec2 offset = {offset} * pixel_norm;
	vec4 sum = texture2D(tex_src, uv) * 4.0;
	sum += texture2D(tex_src, uv - vec2(0.5, 0.5) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, 0.5) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, -0.5) * offset);
	sum += texture2D(tex_src, uv - vec2(0.5, -0.5) * offset);
	gl_FragColor = sum / 8.0;
}}
"
    )
}

pub fn frag_up(offset: &str) -> String {
    format!(
        "#version 120
uniform sampler2D tex_src;
uniform vec2 pixel_norm;
uniform float opacity;
varying vec2 uv;
float mask_factor();
void main() {{
	vec2 offset = {offset} * pixel_norm;
	vec4 sum = texture2D(tex_src, uv + vec2(-1.0, 0.0) * offset);
	sum += texture2D(tex_src, uv + vec2(-0.5, 0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(0.0, 1.0) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, 0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(1.0, 0.0) * offset);
	sum += texture2D(tex_src, uv + vec2(0.5, -0.5) * offset) * 2.0;
	sum += texture2D(tex_src, uv + vec2(0.0, -1.0) * offset);
	sum += texture2D(tex_src, uv + vec2(-0.5, -0.5) * offset) * 2.0;
	gl_FragColor = sum / 12.0 * opacity * mask_factor();
}}
"
    )
}

/// `WIN_SHADER_SIMPLE_FRAG` for GLSL 1.20 (`uv` from `VERTEX_SHADER`).
pub const WIN_SHADER_SIMPLE_FRAG: &str = "#version 120
uniform sampler2D tex;
uniform float opacity;
varying vec2 uv;
void main() {
	gl_FragColor = texture2D(tex, uv) * opacity;
}
";
