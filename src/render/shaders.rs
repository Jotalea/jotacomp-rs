// SPDX-License-Identifier: MIT AND MPL-2.0
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/backend/gl/shaders.c (no header; repository default MIT AND MPL-2.0), copied nearly verbatim.
// Upstream copyright holders and the full derivation table are in NOTICE.

//! GLSL sources, verbatim from `src/backend/gl/shaders.c` (only the ones this
//! configuration reaches). The C `GLSL(330, ...)` macro produces `#version 330\n` followed
//! by the body with comments stripped; line structure is irrelevant to the compiler.

pub const DUMMY_FRAG: &str = "#version 330
uniform sampler2D tex;
in vec2 texcoord;
void main() {
	gl_FragColor = texelFetch(tex, ivec2(texcoord.xy), 0);
}
";

pub const FILL_FRAG: &str = "#version 330
uniform vec4 color;
void main() {
	gl_FragColor = color;
}
";

pub const FILL_VERT: &str = "#version 330
layout(location = 0) in vec2 in_coord;
uniform mat4 projection;
void main() {
	gl_Position = projection * vec4(in_coord, 0, 1);
}
";

pub const MASKING_GLSL: &str = "#version 330
uniform sampler2D mask_tex;
uniform vec2 mask_offset;
uniform float mask_corner_radius;
uniform bool mask_inverted;
in vec2 texcoord;
float mask_rectangle_sdf(vec2 point, vec2 half_size) {
	vec2 d = abs(point) - half_size;
	return length(max(d, 0.0));
}
float mask_factor() {
	vec2 mask_size = textureSize(mask_tex, 0);
	vec2 maskcoord = texcoord - mask_offset;
	vec4 mask = texture2D(mask_tex, maskcoord / mask_size);
	if (mask_corner_radius != 0) {
		vec2 inner_size = mask_size - vec2(mask_corner_radius) * 2.0f;
		float dist = mask_rectangle_sdf(maskcoord - mask_size / 2.0f,
		    inner_size / 2.0f) - mask_corner_radius;
		if (dist > 0.0f) {
			mask.r *= (1.0f - clamp(dist, 0.0f, 1.0f));
		}
	}
	if (mask_inverted) {
		mask.rgb = 1.0 - mask.rgb;
	}
	return mask.r;
}
";

pub const WIN_SHADER_GLSL: &str = "#version 330
uniform float opacity;
uniform float dim;
uniform float corner_radius;
uniform float border_width;
uniform bool invert_color;
in vec2 texcoord;
uniform sampler2D tex;
uniform sampler2D brightness;
uniform float max_brightness;
float rectangle_sdf(vec2 point, vec2 half_size) {
	vec2 d = abs(point) - half_size;
	return length(max(d, 0.0));
}

vec4 default_post_processing(vec4 c) {
	vec4 border_color = texture(tex, vec2(0.0, 0.5));
	if (invert_color) {
		c = vec4(c.aaa - c.rgb, c.a);
		border_color = vec4(border_color.aaa - border_color.rgb, border_color.a);
	}
	c = vec4(c.rgb * (1.0 - dim), c.a) * opacity;
	border_color = vec4(border_color.rgb * (1.0 - dim), border_color.a) * opacity;

	vec3 rgb_brightness = texelFetch(brightness, ivec2(0, 0), 0).rgb;
	float brightness = rgb_brightness.r * 0.21 +
	                   rgb_brightness.g * 0.72 +
	                   rgb_brightness.b * 0.07;
	if (brightness > max_brightness) {
		c.rgb = c.rgb * (max_brightness / brightness);
		border_color.rgb = border_color.rgb * (max_brightness / brightness);
	}

	vec4 rim_color = mix(c, border_color, clamp(border_width, 0.0f, 1.0f));

	vec2 outer_size = vec2(textureSize(tex, 0));
	vec2 inner_size = outer_size - vec2(corner_radius) * 2.0f;
	float rect_distance = rectangle_sdf(texcoord - outer_size / 2.0f,
	    inner_size / 2.0f) - corner_radius;
	if (rect_distance > 0.0f) {
		c = (1.0f - clamp(rect_distance, 0.0f, 1.0f)) * rim_color;
	} else {
		float factor = clamp(rect_distance + border_width, 0.0f, 1.0f);
		c = (1.0f - factor) * c + factor * border_color;
	}

	return c;
}

vec4 window_shader();
float mask_factor();

void main() {
	gl_FragColor = window_shader() * mask_factor();
}
";

pub const WIN_SHADER_DEFAULT: &str = "#version 330
in vec2 texcoord;
uniform sampler2D tex;
vec4 default_post_processing(vec4 c);
vec4 window_shader() {
	vec4 c = texelFetch(tex, ivec2(texcoord), 0);
	return default_post_processing(c);
}
";

pub const PRESENT_VERTEX_SHADER: &str = "#version 330
uniform mat4 projection;
layout(location = 0) in vec2 coord;
out vec2 texcoord;
void main() {
	gl_Position = projection * vec4(coord, 0, 1);
	texcoord = coord;
}
";

pub const VERTEX_SHADER: &str = "#version 330
uniform mat4 projection;
uniform float scale = 1.0;
uniform vec2 texorig;
layout(location = 0) in vec2 coord;
layout(location = 1) in vec2 in_texcoord;
out vec2 texcoord;
void main() {
	gl_Position = projection * vec4(coord, 0, scale);
	texcoord = in_texcoord + texorig;
}
";

/// Not from picom: the window shader for pixels where `default_post_processing` is the
/// identity (inside the rim: no corner, no border band) with the features this
/// configuration never enables (dim, invert, max-brightness) left out.
pub const WIN_SHADER_SIMPLE_FRAG: &str = "#version 330
uniform sampler2D tex;
uniform float opacity;
in vec2 texcoord;
void main() {
	gl_FragColor = texelFetch(tex, ivec2(texcoord), 0) * opacity;
}
";
