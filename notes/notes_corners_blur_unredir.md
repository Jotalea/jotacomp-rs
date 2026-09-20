# jotacomp: exact behavior of blur, rounded corners, unredirect, vsync and the event loop

Reference: repo `/home/jotalea/workspace/jotacomp`, branch `rewrite`, HEAD `8abeacf` ("debloat").
All line numbers refer to that checkout. Config in effect is the repo-root `picom.conf`.

Global facts that condition everything below:

* `opt->legacy_backends` defaults to `false` (`src/config.c:483`) and is settable **only** via the
  command-line flag `--legacy-backends` (`src/options.c:116`, `src/options.c:529`). The config-file
  key `experimental-backends` is **not read by anything** (no occurrence in `src/`), so the line
  `experimental-backends = true;` in `picom.conf` is silently ignored — harmless, because the new
  ("experimental") backends are already the default. Consequently `paint_all_new()`
  (`src/backend/backend.c:129`) is the render path and `paint_all()` / `src/render.c` /
  `src/opengl.c` are dead code in this configuration.
* `src/dbus.c` is **not in the build** (`src/meson.build:10-12` lists the sources; `dbus.c` is
  absent, and `meson.build`/`meson_options.txt` contain no `dbus` option). So references inside
  `dbus.c` (e.g. `unredir_if_possible_delay` at `src/dbus.c:1184`) are dead text, not evidence that
  the option exists.
* The window stack list head `ps->window_stack` holds the **topmost** window first:
  `restack_top()` moves a window to `ps->window_stack.next` (`src/win.c:2401-2409`) and
  `restack_bottom()` is `restack_above(ps, w, 0)` → `new_next = &ps->window_stack`
  (`src/win.c:2368-2394`). Therefore `win_stack_foreach_managed` (`src/win.h:33-34`) iterates
  **top → bottom**.

---

## A. Is blur ever applied, given `blur: { method = "dual_kawase"; background = false; ... }`?

### **Definitive answer: YES. Blur is applied.** `background = false` inside the `blur:` block is silently discarded.

#### A.1 Config parsing of the `blur:` block

`src/config_libconfig.c:458-470` is the entire handling of the `blur:` group:

```c
config_setting_t *blur_cfg = config_lookup(&cfg, "blur");
if (blur_cfg) {
        if (config_setting_lookup_string(blur_cfg, "method", &sval)) {
                enum blur_method method = parse_blur_method(sval);
                if (method >= BLUR_METHOD_INVALID) {
                        log_warn("Invalid blur method %s, ignoring.", sval);
                } else {
                        opt->blur_method = method;
                }
        }

        config_setting_lookup_int(blur_cfg, "strength", &opt->blur_strength);
}
```

Only `method` and `strength` are read. **`background`, `background-frame` and `background-fixed`
inside the `blur:` group are never looked up.** The keys that *do* exist are top-level, hyphenated
names (`src/config_libconfig.c:412-421`):

```c
// --blur-background
if (config_lookup_bool(&cfg, "blur-background", &ival) && ival) {
        if (opt->blur_method == BLUR_METHOD_NONE) {
                opt->blur_method = BLUR_METHOD_DUAL_KAWASE;
        }
}
// --blur-background-frame
lcfg_lookup_bool(&cfg, "blur-background-frame", &opt->blur_background_frame);
// --blur-background-fixed
lcfg_lookup_bool(&cfg, "blur-background-fixed", &opt->blur_background_fixed);
```

libconfig path syntax uses `.` as the separator, so `"blur-background"` is a single flat name and
never resolves to `blur.background`. Note also the asymmetry at `:413`: `blur-background = true`
can only *promote* `BLUR_METHOD_NONE` → `BLUR_METHOD_DUAL_KAWASE`; there is **no code path
anywhere that resets `blur_method` back to `BLUR_METHOD_NONE` from a boolean.** (The only
`blur_method = BLUR_METHOD_NONE` assignment outside the defaults is `src/render.c:944`, in the
legacy-backend init, and that is unreachable here.)

Resulting option state for this config:

| field | value | cite |
|---|---|---|
| `opt->blur_method` | `BLUR_METHOD_DUAL_KAWASE` (set at `:465`; default is `BLUR_METHOD_NONE`) | `src/config.c:524`, `src/config_libconfig.c:465` |
| `opt->blur_strength` | `16` | `src/config_libconfig.c:469` |
| `opt->blur_background_frame` | `false` (default, never set) | `src/config.c:526` |
| `opt->blur_background_fixed` | `false` (default, never set) | `src/config.c:527` |
| `opt->blur_background_blacklist` | `class_g='slop'`, `_GTK_FRAME_EXTENTS@:c` | `src/config_libconfig.c:395` |

`parse_blur_method` accepts only `"dual_kawase"`, `"kawase"` (deprecated alias → dual_kawase) and
`"none"` (`src/config.c:162-174`).

#### A.2 Per-wintype default

`get_cfg()` calls `set_default_winopts(opt, winopt_mask, shadow_enable, fading_enable,
opt->blur_method != BLUR_METHOD_NONE)` (`src/options.c:617-618`), and inside
`set_default_winopts` (`src/config.c:419-422`):

```c
if (!mask[i].blur_background) {
        mask[i].blur_background = true;
        opt->wintype_option[i].blur_background = blur_enable;
}
```

Since `blur_method == DUAL_KAWASE`, `blur_enable == true`, so **every** wintype gets
`blur_background = true` (no `wintypes:` block exists in `picom.conf` to override it).

Strength sanitization: `blur_strength > 20` would be capped to 20 (`src/options.c:628-633`); 16 is
in range.

#### A.3 `win_determine_blur_background` / `w->blur_background`

`src/win.c:1287-1306`:

```c
static void win_determine_blur_background(session_t *ps, struct managed_win *w) {
        if (w->a.map_state != XCB_MAP_STATE_VIEWABLE) return;

        bool blur_background_new = ps->o.blur_method != BLUR_METHOD_NONE;
        if (blur_background_new) {
                if (!ps->o.wintype_option[w->window_type].blur_background) {
                        blur_background_new = false;
                } else if (c2_match(ps, w, ps->o.blur_background_blacklist, NULL)) {
                        blur_background_new = false;
                }
        }
        win_set_blur_background(ps, w, blur_background_new);
}
```

So `w->blur_background == true` for every viewable window except those matching
`blur-background-exclude` (`class_g='slop'` or having a `_GTK_FRAME_EXTENTS` property — i.e. all
CSD GTK windows are excluded). Called from `win_on_factor_change` (`src/win.c:1365`).
`win_set_blur_background` (`src/win.c:1272-1282`) adds damage on change.

#### A.4 The run-time test in `paint_all_new`

`src/backend/backend.c:265-271`:

```c
auto real_win_mode = w->mode;
...
if (w->blur_background &&
    (real_win_mode == WMODE_TRANS ||
     (ps->o.blur_background_frame && real_win_mode == WMODE_FRAME_TRANS))) {
```

With `blur_background_frame == false`, the second disjunct is dead: a `WMODE_FRAME_TRANS` window
gets **no blur at all** (not "frame-only blur"). Blur therefore happens iff
`w->blur_background && w->mode == WMODE_TRANS`.

`win_calc_mode` (`src/win.c:999-1027`):

```c
winmode_t win_calc_mode(const struct managed_win *w) {
        if (w->opacity < 1.0) return WMODE_TRANS;
        if (win_has_alpha(w)) {
                if (w->client_win == XCB_NONE) return WMODE_TRANS;
                if (win_client_has_alpha(w)) return WMODE_TRANS;
                if (win_has_frame(w)) return WMODE_FRAME_TRANS;
        }
        return WMODE_SOLID;
}
```

Note it tests `w->opacity` (the *current*, animated/faded value), not `opacity_target`.
`w->mode` is recomputed both in `win_on_factor_change` (`src/win.c:1367`) and every frame in
`paint_preprocess` (`src/picom.c:800`).

`win_calc_opacity_target` (`src/win.c:1043-1078`) gives, in priority order:
`has_opacity_prop` (`_NET_WM_WINDOW_OPACITY`; `detect-client-opacity = true` makes the client
window's property count too) > `opacity_is_set` (an `opacity-rule` matched) > wintype opacity
(unset here) > `active_opacity` **if `win_is_focused_raw()`** > `inactive_opacity` **if
`!w->focused`**.

With `active-opacity = 0.99` and `inactive-opacity = 0.9`:

* the physically focused window (`ps->active_win == w`, `src/win.c:2969-2971`) gets `0.99` →
  `WMODE_TRANS` → **blurred**;
* windows with `w->focused == false` get `0.9` → `WMODE_TRANS` → **blurred**;
* **the gap**: `w->focused == true` but not raw-focused leaves `opacity == 1.0`. Given this
  config, that happens for windows forced focused by `win_update_focused`
  (`src/win.c:133-155`): `wintype_option[type].focus` (true for all types except the
  `nofocus_type` set, `src/config.c:399-405`), `mark-wmwin-focused && w->wmwin`,
  `mark-ovredir-focused && w->base.id == w->client_win && !w->wmwin`, a `focus-exclude` match
  (`Polybar`, `slop`), or leader-group focus via `track_leader`
  (`detect-transient`/`detect-client-leader` both true → `opt->track_leader = true`,
  `src/options.c:622-625`). Such a window is `WMODE_SOLID` (if it has no alpha visual) and is
  **not** blurred. In practice on i3 this hits Polybar (also blur-excluded? no — Polybar is only
  in `rounded-corners-exclude`/`shadow-exclude`/`animation-exclude`, so Polybar *is*
  blur-eligible, but being `focus-exclude`d it stays at opacity 1.0 and is only blurred if its
  visual has alpha — which, for a Polybar with transparency, it does → `win_has_alpha` true,
  `client_win == base.id` and no frame → `WMODE_TRANS` → blurred).
* the `opacity-rule` entries for `class_g='code'` (90/80) also force `opacity_is_set`, so VS Code
  is always `WMODE_TRANS` → blurred, focused or not.

#### A.5 What the blur call does

`src/backend/backend.c:275-331`: `blur_opacity` is derived from fade state (0 if
`w->opacity < 1/255`; ramped by `w->opacity / w->opacity_target` while mapping, by
`w->opacity / w->opacity_target_old` while unmapping/destroying, and similarly in
`WSTATE_FADING`). Then for `WMODE_TRANS`:

```c
ps->backend_data->ops->blur(ps->backend_data, blur_opacity,
                            ps->backend_blur_context, w->mask_image, window_coord,
                            &reg_paint_in_bound, &reg_visible);
```

i.e. the blurred region is `reg_bound ∩ reg_paint` (`:257-259`) and the mask is `w->mask_image`.
The mask is bound at `src/backend/backend.c:251-253` only when
`!w->mask_image && (w->bounding_shaped || w->corner_radius != 0)`, and `win_bind_mask`
(`src/win.c:359-373`) sets `IMAGE_PROPERTY_CORNER_RADIUS` on it from `w->corner_radius`. **So the
blur itself is corner-rounded** (via `mask_corner_radius` in `masking_glsl`, applied in
`src/backend/gl/blur.c:112-113` and `:239-240`). For a window with radius 0 and not
bounding-shaped, no mask exists and `gl_blur` uses `gd->default_mask_texture` with
`mask_corner_radius = 0` (`src/backend/gl/blur.c:82`, `:220`).

Blur context: created once per backend init, always with `BLUR_METHOD_DUAL_KAWASE` regardless of
`o.blur_method` (`src/picom.c:428-434`):

```c
struct dual_kawase_blur_args dkargs = {.size = 3, .strength = ps->o.blur_strength};
ps->backend_blur_context = ps->backend_data->ops->create_blur_context(
    ps->backend_data, BLUR_METHOD_DUAL_KAWASE, &dkargs);
```

`strength = 16` maps to level 16 of the table in `generate_dual_kawase_params`
(`src/backend/backend_common.c:396-454`): **`iterations = 5`, `offset = 4.50`,
`expand = (1<<5)*2*ceil(4.50)+1 = 32*2*5+1 = 321`** px in each direction
(`:445-452`). `resize_width/height` returned by `gl_get_blur_size` feed damage expansion in
`paint_all_new` (`src/backend/backend.c:176-204`) multiplied by `t->stacking_rank`, i.e. blur makes
the repaint region very large.

`ps->o.blur_background_fixed` is parsed but **never read anywhere** in the new-backend path (only
`src/dbus.c:1214`, not built) — it has no effect.

#### A.6 The dual-Kawase pipeline as actually executed (strength = 16)

Because blur *is* on, the full GL pipeline matters for a 1:1 reimplementation. Entry point
`gl_blur` (`src/backend/gl/blur.c:403-411`):

```c
bool gl_blur(backend_t *base, double opacity, void *ctx, void *mask, coord_t mask_dst,
             const region_t *reg_blur, const region_t *reg_visible attr_unused) {
	auto gd = (struct gl_data *)base;
	auto bctx = (struct gl_blur_context *)ctx;
	return gl_blur_impl(opacity, bctx, mask, mask_dst, reg_blur, reg_visible,
	                    gd->back_texture,
	                    (geometry_t){.width = gd->width, .height = gd->height},
	                    gd->back_fbo, gd->default_mask_texture);
}
```

So the blur **source and destination are both `gd->back_texture` / `gd->back_fbo`** — the
offscreen buffer already containing everything drawn so far (wallpaper + lower windows). This is
the "read what's behind me" mechanism; there is no separate background copy.

**Context state** (`struct gl_blur_context`, `src/backend/gl/blur.c:9-36`): `npasses = 2`
(down + up), `blur_texture_count = blur_fbo_count = iterations = 5`,
`resize_width = resize_height = expand = 321` (`src/backend/gl/blur.c:676-682`).

**Derivation from `strength = 16`** (`generate_dual_kawase_params`,
`src/backend/backend_common.c:396-454`): level 16 of the table gives
`iterations = 5`, `offset = 4.50`, and
`expand = (1 << iterations) * 2 * ceil(offset) + 1 = 32 * 2 * 5 + 1 = 321`
(`:445-452`). Since `blur_args->strength = 16 > 0`, the `min_radius`/`size` search at `:430-438`
is skipped entirely (`size = 3` from `src/picom.c:429` is unused).

**Texture sizes** are (re)allocated in `gl_blur_impl` whenever the root size changes
(`src/backend/gl/blur.c:274-324`; the `glTexImage2D` is at `:288`):

```c
			if (bctx->method == BLUR_METHOD_DUAL_KAWASE) {
				// Use smaller textures for each iteration (quarter of the
				// previous texture)
				tex_size->width = 1 + ((bctx->fb_width - 1) >> (i + 1));
				tex_size->height = 1 + ((bctx->fb_height - 1) >> (i + 1));
			}
			...
			GLint format = GL_RGBA8;
			glTexImage2D(GL_TEXTURE_2D, 0, format, tex_size->width,
			             tex_size->height, 0, GL_BGRA, GL_UNSIGNED_BYTE, NULL);
```

i.e. for `i = 0..4` the mip chain is `1 + ((W-1) >> (i+1))` × `1 + ((H-1) >> (i+1))` —
half, quarter, …, 1/32 of the screen. `GL_RGBA8`, `GL_LINEAR` filtering, `GL_CLAMP_TO_EDGE`
(`src/backend/gl/blur.c:864-870`, in `gl_create_blur_context`). Each `blur_textures[i]` is permanently attached to
`blur_fbos[i]` (`:293-303`). Textures are **never** resized per-blur — only on root-size change.

**Geometry / which region is blurred** (`src/backend/gl/blur.c:306-392`): two VAOs are built.
`reg_blur` is the clip region passed by `paint_all_new` (`reg_bound ∩ reg_paint`, i.e. the window's
bounding shape intersected with the damage-expanded paint region). Then:

```c
	auto reg_blur_resized =
	    resize_region(reg_blur, bctx->resize_width, bctx->resize_height);
	const rect_t *extent = pixman_region32_extents((region_t *)reg_blur),
	             *extent_resized = pixman_region32_extents(&reg_blur_resized);
```

* `vao[0]` = `reg_blur` itself → used for the **final** draw into the back buffer.
* `vao[1]` = `reg_blur` grown by ±321 px → used for all **intermediate** draws, so the
  down/upsample chain has valid data outside the visible area.
* Both use `x_rect_to_coords(...)` with origin `{extent_resized->x1, extent_resized->y1}`,
  `extent_height = extent_resized->y2 - extent_resized->y1`, and **`y_inverted = false`**
  (`:325-341`), interleaved `GLint` `(vx,vy,tx,ty)`, stride `4*sizeof(GLint)` (`:352-355`, `:366-369`).
* Early-out if the unresized extent has zero width or height (`:310-313`; `nrects` check at `:316-320`), or no rects.

**Downsample loop** (`gl_dual_kawase_blur`, `src/backend/gl/blur.c:137-188`):
`dst_y_fb_coord = fb_height - extent->y2`; `texorig` is set **once** to
`(extent_resized->x1, dst_y_fb_coord)`; then for `i = 0..4`: `scale_factor <<= 1` (so 2,4,8,16,32),
source = `back_texture` for `i == 0` else `blur_textures[i-1]`, target FBO = `blur_fbos[i]`,
`vao[1]`, and uniforms `scale = scale_factor`,
`pixel_norm = (1/tex_width, 1/tex_height)` **of the source**.

Downsample fragment shader, verbatim (`src/backend/gl/blur.c:694-711`; the `%.7g` is substituted
with `offset` = `4.5` via `snprintf`, `:715-720`):

```c
		static const char *FRAG_SHADER_DOWN = GLSL(330,
			uniform sampler2D tex_src;
			uniform float scale = 1.0;
			uniform vec2 pixel_norm;
			in vec2 texcoord;
			out vec4 out_color;
			void main() {
				vec2 offset = %.7g * pixel_norm;
				vec2 uv = texcoord * pixel_norm * (2.0 / scale);
				vec4 sum = texture2D(tex_src, uv) * 4.0;
				sum += texture2D(tex_src, uv - vec2(0.5, 0.5) * offset);
				sum += texture2D(tex_src, uv + vec2(0.5, 0.5) * offset);
				sum += texture2D(tex_src, uv + vec2(0.5, -0.5) * offset);
				sum += texture2D(tex_src, uv - vec2(0.5, -0.5) * offset);
				out_color = sum / 8.0;
			}
		);
```

Built with `gl_create_program_from_str(vertex_shader, shader_str)` (`:723`) — the **same**
`vertex_shader` as the window shader, so `texcoord = in_texcoord + texorig` in pixels; here
`texorig` *is* bound (`:734-738`) unlike in the window program. `glBindFragDataLocation(prog, 0,
"out_color")` at `:730`. Uniforms bound: `pixel_norm`, `texorig`, `scale`, plus `projection`
(`:742-745`).

**Upsample loop** (`src/backend/gl/blur.c:190-253`): for `i = 4..0`: `scale_factor >>= 1`,
source = `blur_textures[i]`, target = `blur_fbos[i-1]` with `vao[1]` and `opacity = 1.0` while
`i > 0`; on the **last** iteration (`i == 0`) target = `target_fbo` (the back FBO) with `vao[0]`
and `opacity = ` the caller's `blur_opacity`.

Upsample fragment shader, verbatim (`src/backend/gl/blur.c:750-771`):

```c
		static const char *FRAG_SHADER_UP = GLSL(330,
			uniform sampler2D tex_src;
			uniform float scale = 1.0;
			uniform vec2 pixel_norm;
			uniform float opacity;
			in vec2 texcoord;
			out vec4 out_color;
			float mask_factor();
			void main() {
				vec2 offset = %.7g * pixel_norm;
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
			}
		);
```

Linked as `gl_create_program_from_strv({vertex_shader, NULL}, {shader_str, masking_glsl, NULL})`
(`:784-786`) — so the **upsample program is the only blur program that includes `masking_glsl`**,
and the mask + corner radius + `opacity` are applied in this single final multiply.

**Mask / corner radius application** (`src/backend/gl/blur.c:215-247`): unit 1 is bound to
`default_mask` (the 1×1 white texture) with `mask_corner_radius = 0`, `mask_inverted = 0`,
`mask_offset = (0,0)` for every intermediate pass; only on the last pass, if `mask != NULL`:

```c
			if (mask) {
				auto inner = (struct gl_texture *)mask->inner;
				glActiveTexture(GL_TEXTURE1);
				glBindTexture(GL_TEXTURE_2D, inner->texture);
				glUniform1i(up_pass->uniform_mask_inverted,
				            mask->color_inverted);
				glUniform1f(up_pass->uniform_mask_corner_radius,
				            (float)mask->corner_radius);
				glUniform2f(
				    up_pass->uniform_mask_offset, (float)(mask_dst.x),
				    (float)(bctx->fb_height - mask_dst.y - inner->height));
			}
```

`mask_dst` is `window_coord = {w->g.x, w->g.y}` (`src/backend/backend.c:310-313`), so
`mask_offset` is the window's top-left converted to GL bottom-up coordinates. The mask carries
`corner_radius = w->corner_radius` (set in `win_bind_mask`, `src/win.c:369-371`), which is how the
**blur is clipped to the rounded rectangle**. With `corner_radius == 0` and an unshaped window no
mask exists (`src/backend/backend.c:251-253`) and `mask_factor()` is 1.

`blur_opacity` reaching `opacity` comes from `paint_all_new` (`src/backend/backend.c:275-305`):
1 normally, 0 when `w->opacity < 1/255`, and `w->opacity / w->opacity_target` (mapping /
fading-in) or `w->opacity / w->opacity_target_old` (unmapping / destroying / fading-out) during
transitions — so blur intensity ramps with the fade.

**Blend state**: `gl_init` sets `glEnable(GL_BLEND)` (`src/backend/gl/gl_common.c:816`) and
`glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)` (`:819`; also restored at `:742` and `:1105`), i.e. all draws are
premultiplied-alpha OVER. The blur result is therefore composited over the back buffer, and the
window body is drawn over it afterwards in the same `paint_all_new` iteration.

**Cleanup per call** (`src/backend/gl/blur.c:383-401`): the 2 VAOs and 4 BOs are generated and
deleted **every** blur call — one blur per blurred window per frame.

#### A.7 Other place `blur_background` matters

`src/picom.c:854`: a window with `opacity*255 < 1` is still marked `to_paint` if
`w->blur_background` is set, so a fully-faded-out window keeps blurring its background.

---

## B. Rounded corners

### B.1 `win_determine_rounded_corners` — the whole computation

`src/win.c:1311-1327`, verbatim:

```c
static void win_determine_rounded_corners(session_t *ps, struct managed_win *w) {
	if (ps->o.corner_radius == 0) {
		w->corner_radius = 0;
		return;
	}

	// Don't round full screen windows & excluded windows
	if ((w && win_is_fullscreen(ps, w)) ||
	    c2_match(ps, w, ps->o.rounded_corners_blacklist, NULL)) {
		w->corner_radius = 0;
		log_debug("Not rounding corners for window %#010x", w->base.id);
	} else {
		w->corner_radius = ps->o.corner_radius;
		log_debug("Rounding corners for window %#010x", w->base.id);
		// Initialize the border color to an invalid value
		w->border_col[0] = w->border_col[1] = w->border_col[2] =
		    w->border_col[3] = -1.0F;
	}
}
```

Notable, and different from upstream picom: **there is no `w->bounding_shaped` / `w->rounded_corners`
check here.** A bounding-shaped window still gets `corner_radius = ps->o.corner_radius`. There is
also no border-width term: `corner_radius` is exactly `16` or `0`, never clamped against
`w->g.border_width` or the window size.

`w->border_col[]` is set to `-1.0` as a sentinel but **is never read anywhere else** in the built
sources (`grep border_col` → only `src/win.h:260` and this function), so it is vestigial.

Called only from `win_on_factor_change` (`src/win.c:1366`). Default `w->corner_radius = 0`
(`src/win.c:1730`).

`ps->o.corner_radius` = 16 from `config_lookup_int(&cfg, "corner-radius", &opt->corner_radius)`
(`src/config_libconfig.c:256`); default 0 (`src/config.c:500`).

Exclusion list from `rounded-corners-exclude` (`src/config_libconfig.c:258`): `class_g='Polybar'`,
`class_g='rofi'`, `window_type='dock'`, `window_type='desktop'`.

### B.2 `detect-rounded-corners`, `bounding_shaped`, `rounded_corners`

`detect_rounded_corners` (`opt->detect_rounded_corners`, default `false` at `src/config.c:487`, set
`true` at `src/config_libconfig.c:271`) has **exactly one use** in the built code:
`src/win.c:2104-2106`, inside `win_update_bounding_shape`:

```c
if (w->bounding_shaped && ps->o.detect_rounded_corners) {
        w->rounded_corners = win_has_rounded_corners(w);
}
```

`w->rounded_corners` is then read in **exactly one** place: the c2 predicate
`rounded_corners` (`src/c2.c:201`, evaluated at `src/c2.c:1365`). Since no condition list in
`picom.conf` uses `rounded_corners`, **`detect-rounded-corners = true` has zero observable effect
in this configuration.** It does not make a shaped window get radius 0, and it does not feed
`w->corner_radius`. (`bounding_shaped` is likewise only exposed as the c2 predicate
`bounding_shaped`, `src/c2.c:200`, `:1364`, plus the mask/shadow decisions below.)

`win_bounding_shaped()` (`src/win.c:936-950`) is an `xcb_shape_query_extents` round trip.
`win_has_rounded_corners()` (`src/win.c:841-870`) is the heuristic "does the bounding region
contain a rectangle at least `max(widthb*(1-ROUNDED_PERCENT), widthb-ROUNDED_PIXELS)` wide and
correspondingly tall". There is **no** `win_is_bounding_shaped()` function in this fork.

`win_update_bounding_shape` (`src/win.c:2049-2119`) otherwise: re-query shaped-ness, reset
`w->bounding_shape` to the local window rect, and if shaped, intersect with the SHAPE bounding
rectangles translated by `w->g.border_width` (`:2093`); then `WIN_FLAGS_IMAGES_STALE`,
`win_release_mask`, `ps->pending_updates = true`, and `win_on_factor_change`.

Where `bounding_shaped` *does* matter: mask binding
(`src/backend/backend.c:251`: `!w->mask_image && (w->bounding_shaped || w->corner_radius != 0)`)
and shadow-from-mask (`src/win.c:379`) — and shadows are off here.

### B.3 Fullscreen check

`win_is_fullscreen` is **purely EWMH**, no geometry comparison (`src/win.c:2942-2944`):

```c
bool win_is_fullscreen(const session_t *ps, const struct managed_win *w) {
	return win_is_fullscreen_xcb(ps->c, ps->atoms, w->client_win);
}
```

and `win_is_fullscreen_xcb` (`src/win.c:2829-2851`) does a **synchronous, uncached**
`xcb_get_property(c, 0, w, a->a_NET_WM_STATE, XCB_ATOM_ATOM, 0, 12)` and scans up to
`reply->length` atoms for `_NET_WM_STATE_FULLSCREEN`. It is queried on `w->client_win`, and it is
re-issued on every `win_on_factor_change` and on **every window, every frame** inside
`paint_preprocess` (`src/picom.c:919`) — i.e. two blocking X round trips per window per frame in
the worst case. A reimplementation should cache this but must reproduce the semantics: fullscreen
is decided by `_NET_WM_STATE_FULLSCREEN` only; a window merely as large as the screen is *not*
fullscreen.

### B.4 Border width

There is no border-width handling in `win_determine_rounded_corners`. It enters only at paint
time, `src/backend/backend.c:371-405`:

```c
ps->backend_data->ops->set_image_property(
    ps->backend_data, IMAGE_PROPERTY_OPACITY, w->win_image, &w->opacity);
ps->backend_data->ops->set_image_property(
    ps->backend_data, IMAGE_PROPERTY_CORNER_RADIUS, w->win_image,
    (double[]){w->corner_radius});
if (w->corner_radius) {
        int border_width = w->g.border_width;
        if (border_width == 0) {
                // Some WM has borders implemented as WM frames
                border_width = min3(w->frame_extents.left,
                                    w->frame_extents.right,
                                    w->frame_extents.bottom);
        }
        ps->backend_data->ops->set_image_property(
            ps->backend_data, IMAGE_PROPERTY_BORDER_WIDTH, w->win_image, &border_width);
        if (w->old_win_image) {
                double zero = 0.0;
                ... set BORDER_WIDTH = 0 and CORNER_RADIUS = 0 on w->old_win_image ...
        }
}
ps->backend_data->ops->set_image_property(
    ps->backend_data, IMAGE_PROPERTY_CUSTOM_SHADER, w->win_image, NULL);
```

So `border_width` = X border width of the toplevel, falling back to
`min(frame_extents.left, .right, .bottom)` from `_NET_FRAME_EXTENTS`
(`win_update_frame_extents`, `src/win.c:2145-2180`). **i3 sets neither an X border width on the
frame nor `_NET_FRAME_EXTENTS`, so `border_width == 0` for i3-managed windows** and the
border-blending branch of the shader is inert. `w->old_win_image` (the animation "ghost") is
explicitly forced to radius 0 / border 0.

Note also `src/backend/gl/gl_common.c:401-405`: a `border_width` larger than `corner_radius` is
clamped to 0 before being uploaded.

Properties are stored on the `struct backend_image` (`src/backend/backend_common.h:34-45`:
`double corner_radius; int border_width;`) by `default_set_image_property`
(`src/backend/backend_common.c:465-484`); `gl_set_image_property` forwards everything except
`IMAGE_PROPERTY_CUSTOM_SHADER` to it (`src/backend/gl/gl_common.c:1174-1186`).

### B.5 How `corner_radius` reaches the shader

`gl_compose` (`src/backend/gl/gl_common.c:549-587`) → `_gl_compose`
(`src/backend/gl/gl_common.c:351-489`). Uniform upload, verbatim
(`src/backend/gl/gl_common.c:377-424`):

```c
if (win_shader->uniform_opacity >= 0)
        glUniform1f(win_shader->uniform_opacity, (float)img->opacity);
if (win_shader->uniform_invert_color >= 0)
        glUniform1i(win_shader->uniform_invert_color, img->color_inverted);
if (win_shader->uniform_tex >= 0)
        glUniform1i(win_shader->uniform_tex, 0);
if (win_shader->uniform_dim >= 0)
        glUniform1f(win_shader->uniform_dim, (float)img->dim);
if (win_shader->uniform_brightness >= 0)
        glUniform1i(win_shader->uniform_brightness, 1);
if (win_shader->uniform_max_brightness >= 0)
        glUniform1f(win_shader->uniform_max_brightness, (float)img->max_brightness);
if (win_shader->uniform_corner_radius >= 0)
        glUniform1f(win_shader->uniform_corner_radius, (float)img->corner_radius);
if (win_shader->uniform_border_width >= 0) {
        auto border_width = img->border_width;
        if (border_width > img->corner_radius) {
                border_width = 0;
        }
        glUniform1f(win_shader->uniform_border_width, (float)border_width);
}
if (win_shader->uniform_time >= 0) { /* CLOCK_MONOTONIC ms */ }

glUniform1i(win_shader->uniform_mask_tex, 2);
glUniform2f(win_shader->uniform_mask_offset, (float)mask_offset.x, (float)mask_offset.y);
if (mask != NULL) {
        glUniform1i(win_shader->uniform_mask_inverted, mask->color_inverted);
        glUniform1f(win_shader->uniform_mask_corner_radius, (GLfloat)mask->corner_radius);
} else {
        glUniform1i(win_shader->uniform_mask_inverted, 0);
        glUniform1f(win_shader->uniform_mask_corner_radius, 0);
}
```

Texture units are bound at `src/backend/gl/gl_common.c:426-437`: unit 2 = mask, unit 1 =
`brightness` (the 1×1 average-color texture from `gl_average_texture_color`, computed only when
`img->max_brightness < 1.0`, `:366-369`; otherwise the bound name is `0`), unit 0 =
`inner->texture` (the window). There is **no `texsize` uniform** in the window shader — the shader reads
`textureSize(tex, 0)` directly. Uniform locations are bound in `gl_win_shader_from_stringv`
(`src/backend/gl/gl_common.c:594-622`): `opacity, invert_color, tex, dim, brightness,
max_brightness, corner_radius, border_width, time, mask_tex, mask_offset, mask_inverted,
mask_corner_radius`. **`texorig` and `scale` from the vertex shader are *not* bound**, so `scale`
keeps its GLSL initializer `1.0` and `texorig` stays at its default `vec2(0,0)`.

### B.6 Shader assembly

`#define GLSL(version, ...) "#version " #version "\n" #__VA_ARGS__` (`src/backend/gl/gl_common.h:288`)
— stringification collapses each shader body onto a single line after the `#version` directive.
`#define QUOTE(...) #__VA_ARGS__` (`:289`). Attribute locations:
`static const GLuint vert_coord_loc = 0; static const GLuint vert_in_texcoord_loc = 1;`
(`src/backend/gl/gl_common.h:285-286`).

The window program is created by (`src/backend/gl/gl_common.c:772-780`):

```c
void *gl_create_window_shader(backend_t *backend_data attr_unused, const char *source) {
	auto win_shader = ccalloc(1, gl_win_shader_t);

	const char *vert_shaders[2] = {vertex_shader, NULL};
	const char *frag_shaders[4] = {win_shader_glsl, masking_glsl, source, NULL};

	if (!gl_win_shader_from_stringv(vert_shaders, frag_shaders, win_shader)) {
```

and the default program is `gl_create_window_shader(NULL, win_shader_default)`
(`src/backend/gl/gl_common.c:864`). So the fragment program is three compilation units linked
together — `win_shader_glsl` + `masking_glsl` + `win_shader_default` — with
`win_shader_glsl` providing `main()` and forward-declaring `window_shader()` and `mask_factor()`.
`_gl_compose` uses `inner->shader` if set, else `gd->default_shader`
(`src/backend/gl/gl_common.c:371-374`); `IMAGE_PROPERTY_CUSTOM_SHADER` is set to `NULL` for every
window every frame (`src/backend/backend.c:402-404`), so the default program is always used here.

#### Vertex shader (`src/backend/gl/shaders.c:174-185`), verbatim

```c
const char vertex_shader[] = GLSL(330,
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
);
```

`texcoord` is therefore in **pixels**, not normalized, which is why the fragment shader uses
`texelFetch`/`textureSize`. `projection` is uploaded once, inside `gl_create_window_shader` itself
(`src/backend/gl/gl_common.c:782-796`), built from `GL_MAX_VIEWPORT_DIMS`:

```c
	GLint viewport_dimensions[2];
	glGetIntegerv(GL_MAX_VIEWPORT_DIMS, viewport_dimensions);
	// Note: OpenGL matrices are column major
	GLfloat projection_matrix[4][4] = {{2.0F / (GLfloat)viewport_dimensions[0], 0, 0, 0},
	                                   {0, 2.0F / (GLfloat)viewport_dimensions[1], 0, 0},
	                                   {0, 0, 0, 0},
	                                   {-1, -1, 0, 1}};

	int pml = glGetUniformLocationChecked(win_shader->prog, "projection");
	glUseProgram(win_shader->prog);
	glUniformMatrix4fv(pml, 1, false, projection_matrix[0]);
	glUseProgram(0);
```

so integer screen coordinates map to NDC. The same matrix is used for the fill, present and blur
programs (`:873-918`, `src/backend/gl/blur.c:843-847`).

#### Main window fragment unit `win_shader_glsl` (`src/backend/gl/shaders.c:92-153`), verbatim

```c
const char win_shader_glsl[] = GLSL(330,
	uniform float opacity;
	uniform float dim;
	uniform float corner_radius;
	uniform float border_width;
	uniform bool invert_color;
	in vec2 texcoord;
	uniform sampler2D tex;
	uniform sampler2D brightness;
	uniform float max_brightness;
	// Signed distance field for rectangle center at (0, 0), with size of
	// half_size * 2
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
		// Ref: https://en.wikipedia.org/wiki/Relative_luminance
		float brightness = rgb_brightness.r * 0.21 +
		                   rgb_brightness.g * 0.72 +
		                   rgb_brightness.b * 0.07;
		if (brightness > max_brightness) {
			c.rgb = c.rgb * (max_brightness / brightness);
			border_color.rgb = border_color.rgb * (max_brightness / brightness);
		}

		// Rim color is the color of the outer rim of the window, if there is no
		// border, it's the color of the window itself, otherwise it's the border.
		// Using mix() to avoid a branch here.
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
);
```

Semantics to reproduce exactly:

* The rounded rectangle is an **SDF of the whole texture extent** (`textureSize(tex,0)` = the
  window pixmap size, i.e. `widthb × heightb`), centered at `outer_size/2`, with half-extents
  `inner_size/2 = (outer_size - 2*corner_radius)/2`, minus `corner_radius`.
  `rectangle_sdf` returns `length(max(abs(point) - half_size, 0.0))` — an **exterior-only** SDF
  (0 inside).
* Antialiasing is a 1-pixel linear ramp: outside (`rect_distance > 0`) the color is
  `(1 - clamp(rect_distance, 0, 1)) * rim_color`; note this multiplies the *whole premultiplied*
  color, alpha included.
* Inside, `factor = clamp(rect_distance + border_width, 0, 1)` blends toward `border_color`, which
  is sampled as `texture(tex, vec2(0.0, 0.5))` — the left edge, vertical middle of the window
  texture (normalized coords, so `sampler` wrap/filter settings apply). With `border_width == 0`
  and `rect_distance <= 0`, `factor == 0` inside and `factor` ramps to… note `rect_distance` is 0
  everywhere strictly inside because the SDF has no negative interior, so `factor == 0` and
  `c` is unchanged. **This is the i3 case.**
* `dim` and `invert_color` are 0/false here (no `dim` in config, no invert rule).
  `max_brightness` defaults to 1 (`default_new_backend_image`, `src/backend/backend_common.c:493-503`),
  so the `brightness` texture is 0 (unit 1 bound to texture 0, `:432-433` of gl_common) and the
  `brightness > max_brightness` branch is not taken.

#### `win_shader_default` (`src/backend/gl/shaders.c:155-163`), verbatim

```c
const char win_shader_default[] = GLSL(330,
	in vec2 texcoord;
	uniform sampler2D tex;
	vec4 default_post_processing(vec4 c);
	vec4 window_shader() {
		vec4 c = texelFetch(tex, ivec2(texcoord), 0);
		return default_post_processing(c);
	}
);
```

#### `masking_glsl` (`src/backend/gl/shaders.c:64-91`), verbatim

```c
const char masking_glsl[] = GLSL(330,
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
);
```

When `_gl_compose` is called with `mask == NULL` (the normal window-body compose,
`src/backend/backend.c:416-418`), `mask_tex` is `gd->default_mask_texture`
(`src/backend/gl/gl_common.c:360`) and `mask_corner_radius = 0`, so `mask_factor()` returns that
texture's red channel. The default mask is a 1×1 `GL_RED` texture holding `0xff`
(`src/backend/gl/gl_common.c:852-862`):

```c
	gd->default_mask_texture = gl_new_texture(GL_TEXTURE_2D);
	...
	glBindTexture(GL_TEXTURE_2D, gd->default_mask_texture);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RED, 1, 1, 0, GL_RED, GL_UNSIGNED_BYTE,
	             (GLbyte[]){'\xff'});
```

giving `mask_factor() == 1.0`. Note the mask path is therefore a **multiply, not a discard** — the
rounded-corner cut for the window body comes from `default_post_processing`, not from the mask.

### B.7 Vertex/texture coordinate generation for a window

`gl_compose` (`src/backend/gl/gl_common.c:549-587`), verbatim:

```c
void gl_compose(backend_t *base, void *image_data, coord_t image_dst, void *mask,
                coord_t mask_dst, const region_t *reg_tgt,
                const region_t *reg_visible attr_unused, bool lerp) {
	auto gd = (struct gl_data *)base;
	struct backend_image *img = image_data;
	auto inner = (struct gl_texture *)img->inner;

	// Painting
	int nrects;
	const rect_t *rects;
	rects = pixman_region32_rectangles((region_t *)reg_tgt, &nrects);
	if (!nrects) {
		// Nothing to paint
		return;
	}
	...
	auto coord = ccalloc(nrects * 16, GLint);
	auto indices = ccalloc(nrects * 6, GLuint);
	coord_t mask_offset = {.x = mask_dst.x - image_dst.x, .y = mask_dst.y - image_dst.y};
	x_rect_to_coords(nrects, rects, image_dst, inner->height, inner->height,
	                 gd->height, inner->y_inverted, coord, indices);

	if (lerp) {
		for (unsigned int i = 2; i < 16; i+=4) {
			coord[i+0] = lerp_range(0, mask_offset.x, 0, inner->width, coord[i+0]);
			coord[i+1] = lerp_range(0, mask_offset.y, 0, inner->height, coord[i+1]);
		}
	}

	_gl_compose(base, img, gd->back_fbo, mask, mask_offset, coord, indices, nrects);
```

`x_rect_to_coords` (`src/backend/gl/gl_common.c:493-545`), verbatim core:

```c
	image_dst.y = root_height - image_dst.y;
    image_dst.y -= extent_height;


	for (int i = 0; i < nrects; i++) {
		// Y-flip. Note after this, crect.y1 > crect.y2
		rect_t crect = rects[i];
		crect.y1 = root_height - crect.y1;
		crect.y2 = root_height - crect.y2;

		// Calculate texture coordinates
		// (texture_x1, texture_y1), texture coord for the _bottom left_ corner
		GLint texture_x1 = crect.x1 - image_dst.x,
		      texture_y1 = crect.y2 - image_dst.y,
		      texture_x2 = texture_x1 + (crect.x2 - crect.x1),
		      texture_y2 = texture_y1 + (crect.y1 - crect.y2);

		// X pixmaps might be Y inverted, invert the texture coordinates
		if (y_inverted) {
			texture_y1 = texture_height - texture_y1;
			texture_y2 = texture_height - texture_y2;
		}

		// Vertex coordinates
		auto vx1 = crect.x1;
		auto vy1 = crect.y2;
		auto vx2 = crect.x2;
		auto vy2 = crect.y1;

		memcpy(&coord[i * 16],
		       ((GLint[][2]){
		           {vx1, vy1},
		           {texture_x1, texture_y1},
		           {vx2, vy1},
		           {texture_x2, texture_y1},
		           {vx2, vy2},
		           {texture_x2, texture_y2},
		           {vx1, vy2},
		           {texture_x1, texture_y2},
		       }),
		       sizeof(GLint[2]) * 8);

		GLuint u = (GLuint)(i * 4);
		memcpy(&indices[i * 6],
		       ((GLuint[]){u + 0, u + 1, u + 2, u + 2, u + 3, u + 0}),
		       sizeof(GLuint) * 6);
	}
```

Key points for 1:1:

* Per damage rect, 4 vertices interleaved `(vx, vy, tx, ty)` as **`GLint`**, stride
  `4*sizeof(GLint)`, texcoord attribute at byte offset `2*sizeof(GLint)`
  (`src/backend/gl/gl_common.c:450-453`), 6 indices `0,1,2,2,3,0`.
* `image_dst` is the window's top-left in X coords; it is flipped
  (`root_height - y`) and then reduced by `extent_height` (= `inner->height` for a window compose),
  so the "origin" used for texture coords is the GL bottom-left of the image.
* `extent_height == texture_height == inner->height` for `gl_compose` — the two parameters exist
  so shadow composes can differ.
* The y flip of texture coordinates happens only when `inner->y_inverted` (true for X pixmaps).
* No `crop` parameter exists in this fork; `reg_tgt` is the crop.

**The `lerp` parameter is fork-specific** (`src/utils.h:144-147`):

```c
static inline int attr_const lerp_range(int a, int b, int c, int d, int value) {
	ASSERT_IN_RANGE(value, a, b);
	return (d-c)*(value-a)/(b-a) + c;
}
```

`gl_compose` rescales the **texture y** coords (indices `2,6,10,14` → `coord[i+0]` is `tx`,
`coord[i+1]` is `ty`; the loop starts at 2 and steps 4, so it rewrites both `tx` and `ty` of each
vertex) from the range `[0, mask_offset]` to `[0, inner->width/height]`. That is: callers pass a
fake `mask_dst` to encode a *destination extent*, and the texture is stretched to fill it. The
call sites:

* `src/backend/backend.c:266-267` and `:416-418`: `window_coord = {w->g.x, w->g.y}`,
  `dest_coord = {w->g.x + w->widthb, w->g.y + w->heightb}` → `mask_offset = {widthb, heightb}`,
  `lerp = true`. When the window's *animated* `w->g` differs from the pixmap size, this stretches
  the image — this is how the zoom animation scales the window content.
* `src/backend/backend.c:95-97` in `process_window_for_painting` — same trick with the cloned
  image.
* `src/backend/backend.c:226-228` for the root/wallpaper image:
  `(coord_t){0}` and `{ps->root_width, ps->root_height}`, `lerp = true`.
* Shadow compose passes `lerp = false` (`src/backend/backend.c:360-362`).

---

## C. Unredirection

### C.1 Options

`unredir_if_possible` is `true` (`src/config_libconfig.c` reads `unredir-if-possible` via
`lcfg_lookup_bool`; declared `src/config.h:113`). `unredir_if_possible_blacklist` is parsed from
`unredir-if-possible-exclude` (`src/config_libconfig.c:398-400`) = `class_g='slop'`, `name='slop'`.

**`unredir-if-possible-delay` does not exist in this fork.** There is no `unredir_if_possible_delay`
field in `options_t` (`src/config.h:110-116` has only `unredir_if_possible` and
`unredir_if_possible_blacklist`), no parser for it, and no `unredir_timer`. The only textual
occurrence is `src/dbus.c:1184`, and `dbus.c` is not built (`src/meson.build:10-12`). So there is
**no delay: unredirection is immediate**, in the same `paint_preprocess` call in which the
condition first becomes true. A reimplementation should not add a timer.

Likewise there is no `reg_ignore_expire` field; its role is served by the per-window
`w->reg_ignore_valid` plus the local `reg_ignore_valid` accumulator in `paint_preprocess`
(`src/picom.c:819`, `:825-828`, `:951-953`).

### C.2 The per-window exclusion flag

`src/win.c:1372-1376`, in `win_on_factor_change`:

```c
if (w->a.map_state == XCB_MAP_STATE_VIEWABLE) {
        w->unredir_if_possible_excluded =
            c2_match(ps, w, ps->o.unredir_if_possible_blacklist, NULL);
}
```

So the match is evaluated against **each candidate window itself** (the topmost painted window, or
any window setting `_NET_WM_BYPASS_COMPOSITOR`), cached in `w->unredir_if_possible_excluded`
(`src/win.h:186`), and refreshed on every factor change.

### C.3 The exact condition, in `paint_preprocess`

Iteration is **top → bottom** (see the preamble). `bool unredir_possible = false; bool is_highest = true;`
at `src/picom.c:816-819`. Inside the loop, after the `to_paint` filtering and `reg_ignore`
computation:

`src/picom.c:914-935`:

```c
		// (Un)redirect screen
		// We could definitely unredirect the screen when there's no window to
		// paint, but this is typically unnecessary, may cause flickering when
		// fading is enabled, and could create inconsistency when the wallpaper
		// is not correctly set.
		if (ps->o.unredir_if_possible && is_highest) {
			if (w->mode == WMODE_SOLID && win_is_fullscreen(ps, w) &&
			    !w->unredir_if_possible_excluded) {
				unredir_possible = true;
			}
		}

		// Unredirect screen if some window is requesting compositor bypass, even
		// if that window is not on the top.
		if (ps->o.unredir_if_possible && win_is_bypassing_compositor(ps, w) &&
		    !w->unredir_if_possible_excluded) {
			// Here we deviate from EWMH a bit. EWMH says we must not
			// unredirect the screen if the window requesting bypassing would
			// look different after unredirecting. Instead we always follow
			// the request.
			unredir_possible = true;
		}
```

and `src/picom.c:944-947`:

```c
		// If the screen is not redirected and the window has redir_ignore set,
		// this window should not cause the screen to become redirected
		if (!(ps->o.wintype_option[w->window_type].redir_ignore && !ps->redirected)) {
			is_highest = false;
		}
```

So the condition is, in full:

1. `ps->o.unredir_if_possible` is true, **and**
2. the window is the **topmost window that is `to_paint`** and whose wintype is not
   `redir_ignore` while already unredirected (`redir_ignore` defaults to `false` for all wintypes,
   `src/config.c:427-430`, and no `wintypes:` block sets it → `is_highest` becomes false at the
   first painted window), **and**
3. `w->mode == WMODE_SOLID` — note **`WMODE_SOLID`, not merely "opaque"**; there is no separate
   `win_is_solid()` in this fork, and `is_focused` is **not** part of the test, **and**
4. `win_is_fullscreen(ps, w)` — `_NET_WM_STATE_FULLSCREEN` on `w->client_win`, **and**
5. `!w->unredir_if_possible_excluded`.

Independently, **any** window (not just the topmost) with `_NET_WM_BYPASS_COMPOSITOR == 1`
(`win_is_bypassing_compositor`, `src/win.c:2951-2966`, also an uncached property fetch per window
per frame) and not excluded forces `unredir_possible = true`.

Then `src/picom.c:962-991`:

```c
	// If possible, unredirect all windows and stop painting
	if (ps->o.unredir_if_possible && is_highest && !ps->redirected) {
		// If there's no window to paint, and the screen isn't redirected,
		// don't redirect it.
		unredir_possible = true;
	} else if (ps->screen_is_off) {
		// Screen is off, unredirect
		...
		unredir_possible = true;
	}
	if (unredir_possible) {
		if (ps->redirected) {
			unredirect(ps);
		}
	} else {
		if (!ps->redirected) {
			if (!redirect_start(ps)) {
				return NULL;
			}
		}
	}
```

Two consequences: (a) while unredirected with nothing painted, we stay unredirected; (b) DPMS-off
(`ps->screen_is_off`, polled every 0.5 s by `check_dpms_status`, `src/picom.c:1774`) forces
unredirect regardless of the option.

### C.4 Does `active-opacity = 0.99` prevent unredirect?

**Yes, for the physically focused window.** `win_calc_opacity_target` applies `active_opacity`
only when `win_is_focused_raw(ps, w)` (`src/win.c:1066-1068`), i.e. `ps->active_win == w`.
A fullscreen window that has input focus therefore gets `opacity_target = 0.99`, `w->opacity`
converges to `0.99`, `win_calc_mode` returns `WMODE_TRANS` at the very first test
(`src/win.c:1000-1002`), condition (3) fails, and **the screen is never unredirected** for it.

There is no fullscreen special-case anywhere in `win_calc_opacity_target` /
`win_update_opacity_target` / `win_update_opacity_rule` — `win_is_fullscreen` appears only in
`win_determine_rounded_corners` (`src/win.c:1318`), `paint_preprocess` (`src/picom.c:919`) and the
c2 predicate (`src/c2.c:1356`). So opacity rules are **not** suppressed for fullscreen windows.

The ways a fullscreen window *can* still unredirect with this config:

* It is not raw-focused but `w->focused` is true (see A.4) or it is raw-focused-but... no: raw
  focus always yields 0.99. Concretely: a fullscreen window that is **not** `ps->active_win` yet
  has `w->focused == true` (leader group focus via `detect-transient`/`detect-client-leader`, a
  `focus-exclude` match, `mark-wmwin-focused` with `w->wmwin`, or wintype focus default) skips
  both the `active_opacity` and `inactive_opacity` branches → opacity stays 1.0 → `WMODE_SOLID`
  if the visual has no alpha → **unredirect happens**.
* It sets `_NET_WM_WINDOW_OPACITY` to `OPAQUE` (`has_opacity_prop` wins, `src/win.c:1059-1060`);
  with `detect-client-opacity = true` the client window's property is also consulted.
* It sets `_NET_WM_BYPASS_COMPOSITOR = 1` — then the mode/fullscreen test is bypassed entirely.

Practical summary for a video player going fullscreen under i3: if it takes input focus it gets
0.99 and stays redirected (blurred, composited); if it also sets `_NET_WM_BYPASS_COMPOSITOR` it
unredirects anyway.

### C.5 `redirect_start`

`src/picom.c:1244-1300`, in order:

1. `assert(!ps->redirected)`.
2. If `ps->overlay != XCB_NONE`, **map the overlay first** (`xcb_map_window`) — deliberately
   before redirecting (comment cites the GNOME bug).
3. `XCB_AWAIT_VOID(xcb_composite_redirect_subwindows, ps->c, ps->root, session_redirection_mode(ps))`
   — `session_redirection_mode` is `XCB_COMPOSITE_REDIRECT_MANUAL` whenever the backend has a
   `present` hook (glx does), else `AUTOMATIC` (`src/picom.c:1228-1234`). Failure → fatal
   "Another composite manager is already running".
4. `x_sync(ps->c)`.
5. `initialize_backend(ps)` (`src/picom.c:437-490`): `backend_list[o.backend]->init(ps)` →
   `glx_init`; then `create_shadow_context(shadow_radius)`; then `initialize_blur(ps)` (the
   dual-kawase context, §A.5); then for **every** window in the hash table:
   `win_set_flags(w, WIN_FLAGS_IMAGES_STALE)` and `ps->pending_updates = true` — this is how all
   pixmaps get (re)bound. Pixmaps are **not** fetched synchronously here; they are re-acquired
   lazily by `refresh_images()`/`win_process_image_flags()` on the next
   `handle_pending_updates()`.
6. `ps->ndamage = ps->backend_data->ops->max_buffer_age` (= **5** for glx,
   `src/backend/gl/glx.c:553`), allocate and init the `damage_ring`, `ps->damage = damage_ring + ndamage - 1`.
7. `x_sync(ps->c)`.
8. `ps->redirected = true; ps->first_frame = true;`
9. Re-run `detect_driver()` + `apply_driver_workarounds()` now that a GL context exists.
10. `root_damaged(ps)` — re-fetch the root background pixmap into `ps->root_image`
    (`src/picom.c:996-1020`).
11. `force_repaint(ps)` — full-screen damage.

### C.6 `unredirect`

`src/picom.c:1302-1327`, in order:

1. `destroy_backend(ps)` — releases all window images/masks/shadows and deinits the backend
   (`src/picom.c` `destroy_backend`, which also destroys the shadow context and calls
   `ops->deinit`). Note the GL context and all pixmaps go away.
2. `xcb_composite_unredirect_subwindows(ps->c, ps->root, session_redirection_mode(ps))`.
3. **Unmap the overlay** if present (`xcb_unmap_window`).
4. `pixman_region32_fini` each `damage_ring` entry, `ndamage = 0`, `free(damage_ring)`,
   `damage_ring = damage = NULL`.
5. `x_sync(ps->c)`.
6. `ps->redirected = false`.

`session_destroy` also calls `unredirect` if still redirected (`src/picom.c:2092-2093`).

### C.7 Does unredirect wait for animations/fades?

**No.** `paint_preprocess` runs the animation integrator and `run_fade` *before* the unredirect
decision (`src/picom.c:591-811`), and nothing in the decision at `:914-991` consults
`fade_running`, `animation_running`, `w->animation_progress` or `w->state`. The only
fade-related guard is indirect: a window that is fading is still `to_paint`, so it participates in
the `is_highest` walk; a fading-*in* window has `opacity < target` → `WMODE_TRANS` → cannot
trigger unredirect until the fade completes. But there is no explicit wait, no grace timer, and
`unredirect()` will tear down the backend mid-animation if the condition flips.

### C.8 Does `ps->redirected == false` skip painting?

Yes, almost everything:

* `draw_callback_impl`: `if (ps->redirected) { paint_all_new(...); ps->first_frame = false; }`
  (`src/picom.c:1498-1508`) — otherwise no render and no present at all.
* `add_damage()` returns immediately when `!ps->redirected` (`src/picom.c:171-175`).
* `root_damaged()` returns early (`src/picom.c:1001-1003`).
* Damage events are dropped in `ev_handle` (`src/event.c:603-606`).
* Overlay Expose events are ignored while unredirected (`src/event.c:284`).
* Several `win.c` paths (`:1155`, `:2469`, `:2539`, `:2675`, `:2729`) skip damage/image work.

The libev loop keeps running: X events are still processed, and `queue_redraw` still schedules
`draw_callback`, which will re-run `paint_preprocess` and can call `redirect_start` again.

---

## D. VSync and frame pacing

### D.1 `src/vsync.c` is dead code in this configuration

`vsync_init` has exactly one call site: `src/render.c:931`, inside `init_render()`. And
`init_render()` is only called under `if (ps->o.legacy_backends && !init_render(ps))`
(`src/picom.c:1960`). With `legacy_backends == false`, **`vsync_init` never runs**. For
completeness, the preference order it *would* use (`src/vsync.c:152-204`):

1. Unconditionally, if `bkend_use_glx(ps)`: `vsync_opengl_swc_swap_interval(ps, 0)` to undo Mesa's
   default swap control (`:154-157`).
2. If `!ps->o.vsync` → return true (nothing).
3. If `bkend_use_glx(ps)`: `vsync_opengl_swc_init(ps)` → `vsync_opengl_swc_swap_interval(ps, 1)`,
   which tries **`glXSwapIntervalMESA` → `glXSwapIntervalSGI` → `glXSwapIntervalEXT`** in that
   order (`src/vsync.c:93-108`); on success `ps->vsync_wait = NULL` because "glXSwapBuffers will
   automatically wait for vsync" (`:172-174`).
4. Otherwise: `GLX_OML_sync_control` (`vsync_opengl_oml_wait`, `glXGetSyncValuesOML` +
   `glXWaitForMscOML`), then `GLX_SGI_video_sync` (`vsync_opengl_wait`, `glXGetVideoSyncSGI` +
   `glXWaitVideoSyncSGI`), then DRM `DRM_IOCTL_WAIT_VBLANK` (deprecated, warns at `:160`).

### D.2 What `vsync = true` actually does here

`glx_init` (`src/backend/gl/glx.c:350-356`):

```c
	if (ps->o.vsync) {
		if (!glx_set_swap_interval(1, ps->dpy, tgt)) {
			log_error("Failed to enable vsync.");
		}
	} else {
		glx_set_swap_interval(0, ps->dpy, tgt);
	}
```

`glx_set_swap_interval` (`src/backend/gl/glx.c:215-229`) — note the order and the
short-circuiting differ subtly from vsync.c: it tries MESA, then (if not yet enabled) SGI, then
(if still not) EXT, and EXT is assumed to succeed:

```c
static bool glx_set_swap_interval(int interval, Display *dpy, GLXDrawable drawable) {
	bool vsync_enabled = false;
	if (glxext.has_GLX_MESA_swap_control) {
		vsync_enabled = (glXSwapIntervalMESA((uint)interval) == 0);
	}
	if (!vsync_enabled && glxext.has_GLX_SGI_swap_control) {
		vsync_enabled = (glXSwapIntervalSGI(interval) == 0);
	}
	if (!vsync_enabled && glxext.has_GLX_EXT_swap_control) {
		// glXSwapIntervalEXT doesn't return if it's successful
		glXSwapIntervalEXT(dpy, drawable, interval);
		vsync_enabled = true;
	}
	return vsync_enabled;
}
```

`ps->o.vsync` is read **only** here and in the EGL backend (`src/backend/gl/egl.c:233-239`);
nothing in `picom.c`'s draw path looks at it.

### D.3 Presentation blocks

`src/backend/gl/glx.c:467-474`:

```c
static void glx_present(backend_t *base, const region_t *region attr_unused) {
	struct _glx_data *gd = (void *)base;
	gl_present(base, region);
	glXSwapBuffers(gd->display, gd->target_win);
	if (!gd->gl.is_nvidia) {
		glFinish();
	}
}
```

`gl_present` (`src/backend/gl/gl_common.c:1110-1163`) blits `gd->back_texture` (the offscreen FBO
everything was rendered into) to the default framebuffer, restricted to the damage rects, using
`gd->present_prog` (`present_vertex_shader` + `present_frag`, which applies the Bayer `dither()`
from `dither_glsl`, `src/backend/gl/shaders.c:12-19`, `:186-208`). Note `gl_present` takes the
region **unused by name in glx_present's signature but passed through** — it is `&reg_damage` from
`paint_all_new` (`src/backend/backend.c:466-470`).

So: **yes, `present` blocks.** With swap interval 1, `glXSwapBuffers` blocks until vblank (or the
driver queues it), and on non-NVIDIA drivers the following `glFinish()` blocks until the GPU has
drained. `gd->is_nvidia` is set by string-comparing `GL_VENDOR` to `"NVIDIA Corporation"`
(`src/backend/gl/gl_common.c:947-953`).

### D.4 Frame pacing / scheduler

**There is no vblank scheduler and no `draw_timer` in this fork.** Grep for `vblank` finds only
the legacy DRM/SGI code in `src/vsync.c`. The scheduling machinery is:

* `ps->draw_idle`, an **`ev_idle`** watcher: `ev_idle_init(&ps->draw_idle, draw_callback)`
  (`src/picom.c:1998`).
* `queue_redraw` (`src/picom.c:155-160`):

```c
void queue_redraw(session_t *ps) {
	if (!ps->redraw_needed) {
		ev_idle_start(ps->loop, &ps->draw_idle);
	}
	ps->redraw_needed = true;
}
```

* `draw_callback` (`src/picom.c:1524-1530`) runs `draw_callback_impl` then
  `ev_idle_stop(&ps->draw_idle)`. `ps->redraw_needed = false` at the end of
  `draw_callback_impl` (`src/picom.c:1521`).
* `ps->fade_timer` — `ev_timer` with `fade_timer_callback` → `queue_redraw`
  (`src/picom.c:1383-1386`), armed for `fade_timeout(ps)` ms whenever fading is running
  (`src/picom.c:1483-1489`). `fade_timeout` (`src/picom.c:192-204`) returns the time remaining to
  the next `fade_delta` (10 ms) boundary, clamped to `[0, 2*fade_delta]`.
* `ps->animation_timer` — `ev_timer` with `animation_timer_callback` → `queue_redraw`
  (`src/picom.c:1388-1391`), armed with **`ev_timer_set(&ps->animation_timer, 0, 0)`**, i.e.
  **timeout 0** while an animation is running (`src/picom.c:1491-1496`). Combined with the
  `ev_idle` draw watcher and the blocking `present`, animation frame rate is therefore governed
  purely by `glXSwapBuffers`/`glFinish` — it renders as fast as vblank allows. `animation-delta`
  from the config is parsed into `opt->animation_delta` but is **not** used to time anything here
  (the integrator uses wall-clock `delta_secs`, `src/picom.c:606`).
* `ps->dpms_check_timer` — 0.5 s repeating (`src/picom.c:2156-2158`).

Net effect: the loop is "render whenever something asked for a redraw, then block in
present". No triple buffering, no deadline scheduling.

### D.5 `use-damage`

Default is **`true`** (`src/config.c:492`); `picom.conf` does not set `use-damage`, and the config
parser only overrides it if the key is present (`src/config_libconfig.c:447`:
`lcfg_lookup_bool(&cfg, "use-damage", &opt->use_damage)`). So **`ps->o.use_damage == true`**.
(The legacy-only downgrade at `src/render.c:125-131` — disable if no `GLX_EXT_buffer_age` — does
not run.)

Effect, `src/backend/backend.c:148-158` + `get_damage` (`:27-49`):

```c
	region_t reg_damage;
	if (!ignore_damage) {
		reg_damage = get_damage(ps, !ps->o.use_damage);
	} else { /* whole screen */ }
	if (!pixman_region32_not_empty(&reg_damage)) { return; }
```

```c
region_t get_damage(session_t *ps, bool all_damage) {
	auto buffer_age_fn = ps->backend_data->ops->buffer_age;
	int buffer_age = buffer_age_fn ? buffer_age_fn(ps->backend_data) : -1;
	if (all_damage) { buffer_age = -1; }
	pixman_region32_init(&region);
	if (buffer_age == -1 || buffer_age > ps->ndamage) {
		pixman_region32_copy(&region, &ps->screen_reg);
	} else {
		for (int i = 0; i < buffer_age; i++) {
			auto curr = ((ps->damage - ps->damage_ring) + i) % ps->ndamage;
			pixman_region32_union(&region, &region, &ps->damage_ring[curr]);
		}
		pixman_region32_intersect(&region, &region, &ps->screen_reg);
	}
	return region;
}
```

`glx_buffer_age` (`src/backend/gl/glx.c:476-485`) queries `GLX_BACK_BUFFER_AGE_EXT`, returning
`-1` if the extension is missing or the value is 0. Ring size `ndamage = max_buffer_age = 5`
(`src/backend/gl/glx.c:553`). The ring head advances **after** painting, before present
(`src/backend/backend.c:459-464`):

```c
	ps->damage = ps->damage - 1;
	if (ps->damage < ps->damage_ring) {
		ps->damage = ps->damage_ring + ps->ndamage - 1;
	}
	pixman_region32_clear(ps->damage);
```

With blur enabled, `reg_damage` is grown in place by `blur_width * t->stacking_rank` and
`reg_paint` by the same again (`src/backend/backend.c:195-204`) — with `expand = 321` and a deep
stack this typically degenerates to full-screen repaints, so `use-damage` buys little here. The
`<damage-note>` comment at `:164-171` states the invariant a reimplementation must keep: with
`use_damage`, **nothing outside the damage region may be touched**, because only the damaged
region is cleared with the wallpaper each frame.

---

## E. Startup and event loop

### E.1 `session_init` (`src/picom.c:1570-2082`), in order

1. Copy the static `s_def` defaults into a fresh `session_t`; `list_init_head(&ps->window_stack)`
   (`:1650`); `ps->loop = EV_DEFAULT`; `pixman_region32_init(&ps->screen_reg)`.
2. `ps->dpy = dpy; ps->c = XGetXCBConnection(ps->dpy);` (`:1657-1658`).
3. `XSetErrorHandler(xerror)`; read screen: `scr`, `vis`, `depth`, `root`, `root_width`,
   `root_height` (`:1662-1672`).
4. **`XSelectInput` on root, early** (`:1674-1685`), via
   `xcb_change_window_attributes_checked(..., XCB_CW_EVENT_MASK, ...)` (`:1676`) with mask
   `XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY | XCB_EVENT_MASK_EXPOSURE | XCB_EVENT_MASK_STRUCTURE_NOTIFY | XCB_EVENT_MASK_PROPERTY_CHANGE`.
5. `xcb_prefetch_extension_data` for render, composite, damage, shape, xfixes, randr, present,
   sync, glx, dpms (`:1686-1695`).
6. Extension queries, in this order (`:1697-1780`):
   * **Render** — required, fatal if absent; record `first_event`/`first_error`.
   * **Composite** — required; record major opcode/event/error; then
     `xcb_composite_query_version(XCB_COMPOSITE_MAJOR_VERSION, XCB_COMPOSITE_MINOR_VERSION)` and
     **fatal unless ≥ 0.2**.
   * **Damage** — required; `xcb_damage_query_version(MAJOR, MINOR)` (reply discarded).
   * **XFixes** — required; `xcb_xfixes_query_version(MAJOR, MINOR)` (reply discarded).
   * `ps->damaged_region = x_new_id(); xcb_xfixes_create_region(..., 0, NULL)` (`:1751-1755`).
   * **GLX** — optional, sets `ps->glx_exists` (`:1757-1762`).
   * **DPMS** — optional (`:1764`); if present, `xcb_dpms_info` → `ps->screen_is_off`, and start
     `ps->dpms_check_timer` (`ev_timer_init(&ps->dpms_check_timer, check_dpms_status, 0, 0.5)`
     at `:1774`, started immediately).
7. `parse_config(&ps->o, config_file, &shadow_enabled, &fading_enable, winopt_mask)`
   (`:1783-1784`), then `get_cfg(&ps->o, argc, argv, ...)` for command-line options (`:1791`).
   Note: config file is parsed **after** the X extension queries and DPMS timer start.
8. Optional log-file switch (`:1797-1811`).
9. `ps->atoms = init_atoms(ps->c)` (`:1818`); fill `ps->atoms_wintypes[]` for all 14 wintypes
   (`:1819-1836`).
10. `c2_list_postprocess` for every condition list: unredir, shadow, fade, blur, opacity rules,
    rounded corners, focus, animation (`:1839-1848`).
11. Query **Shape**, **RandR**, **Present** (with `xcb_present_query_version`), **Sync** (with
    `xcb_sync_initialize`, requiring ≥ 3.1 for fences) (`:1857-1902`).
12. `ps->sync_fence = x_new_id(); xcb_sync_create_fence_checked(root, sync_fence, 0)` if
    `xsync_exists` (`:1903-1922`).
13. `rebuild_screen_reg(ps)` (`:1925`).
14. If `session_redirection_mode(ps) == XCB_COMPOSITE_REDIRECT_MANUAL` (true for glx)
    (`:1927`): `register_cm(ps)` — create `ps->reg_win`, acquire the `_NET_WM_CM_S<scr>`
    selection, fatal if another CM owns it (`src/picom.c:1063-1177`); then **`init_overlay(ps)`**
    (`:1943`, body at `src/picom.c:1182-1222`): `xcb_composite_get_overlay_window(root)` →
    `ps->overlay`; set the overlay's SHAPE **bounding** mask to empty (`xcb_shape_mask`,
    `SO_SET`, `SK_BOUNDING`, 0,0,0) and its **input** shape to empty (`xcb_shape_rectangles`,
    `SK_INPUT`, no rects); select `XCB_EVENT_MASK_EXPOSURE` on it; and **unmap it** ("we will map
    it when needed in redirect_start"). Falls back to painting on the root if no overlay
    (`session_get_target_window`, `src/picom.c:1224-1226`).
15. `detect_driver` + `apply_driver_workarounds` (pre-backend pass) (`:1956-1957`).
16. `if (ps->o.legacy_backends && !init_render(ps))` (`:1960`) — **skipped** here, so `vsync_init`
    is never called.
17. `file_watch_init` (`:1965`) + `file_watch_add(config_file, config_file_change_cb)` — editing
    the config triggers `reset_enable` → `ev_break(EVBREAK_ALL)` → full restart (`:1965-1969`).
18. `x_update_randr_monitors(ps)` (`:1980`).
19. Create `ps->root_picture` (root drawable, `subwindowmode = IncludeInferiors`) and
    `ps->tgt_picture` (overlay if any, else `= root_picture`) (`:1982-1995`).
20. **libev watcher setup** (`:1996-2026`):
    * `ev_io_init(&ps->xiow, x_event_callback, ConnectionNumber(ps->dpy), EV_READ)` +
      `ev_io_start` (`:1996-1997`).
    * `ev_idle_init(&ps->draw_idle, draw_callback)` (`:1998`) — not started; `queue_redraw`
      starts it.
    * `ev_init(&ps->fade_timer, fade_timer_callback)` (`:2000`) — not started.
    * `ev_signal_init/start` for `SIGUSR1` → `reset_enable` and `SIGINT` → `exit_enable`
      (`:2003-2006`).
    * `ev_prepare_init(&ps->event_check, handle_queued_x_events)` (`:2022`),
      `ev_set_priority(&ps->event_check, EV_MINPRI)` (`:2025`), `ev_prepare_start` (`:2026`) —
      drains `xcb_poll_for_queued_event` right before the loop sleeps. **There is no `ev_check`
      watcher.**
21. `xcb_grab_server_checked` (`:2028`); `x_discard_events(ps->c)` (`:2041`);
    `xcb_query_tree(root)` (`:2043-2044`); `xcb_ungrab_server_checked` (`:2046`).
22. For each child of root, bottom-to-top:
    `add_win_above(ps, children[i], i ? children[i-1] : XCB_NONE)` (`:2063`).
23. `ps->pending_updates = true` (`:2073`).
24. `ev_init(&ps->animation_timer, animation_timer_callback)` (`:2075`).

**`redirect_start` is NOT called from `session_init`.** It happens lazily, the first time
`paint_preprocess` runs and decides the screen must be redirected (`src/picom.c:986-988`).
`session_run` (`src/picom.c:2252-2256`) is simply:

```c
static void session_run(session_t *ps) {
	// Let's draw our first frame!
	queue_redraw(ps);
	ev_run(ps->loop, 0);
}
```

### E.2 Loop structure

* `ev_io` on the X fd → `x_event_callback` (`src/picom.c:1532-1539`): polls **one** event with
  `xcb_poll_for_event` and dispatches `ev_handle`.
* `ev_prepare` (min priority) → `handle_queued_x_events` (`src/picom.c:1330-1349`): drains
  `xcb_poll_for_queued_event` in a loop, then `XFlush(ps->dpy)` + `xcb_flush(ps->c)`, then
  `xcb_connection_has_error` → fatal `exit(1)`.
* `ev_idle` → `draw_callback` → `draw_callback_impl`, self-stopping.
* `ev_timer`s: `fade_timer`, `animation_timer`, `dpms_check_timer`. No `draw_timer`.
* `ev_signal`s: SIGUSR1 (reset), SIGINT (quit). `main()` wraps `session_init`/`session_run`/
  `session_destroy` in a loop so a reset re-initializes everything.

### E.3 Order of operations inside `draw_callback_impl` (`src/picom.c:1445-1522`)

1. **`handle_pending_updates(EV_A_ ps)`** (`src/picom.c:1393-1443`) — only does work if
   `ps->pending_updates`; inside, in order:
   1. `xcb_grab_server_checked` (fatal on error → `quit`), `ps->server_grabbed = true`.
   2. `handle_queued_x_events(EV_A_ &ps->event_check, 0)` — catch up with X.
   3. `handle_new_windows(ps)` (`:1351-1369`) — `fill_win()` each `is_new` window; mark viewable
      ones `WIN_FLAGS_MAPPED` and `ever_damaged = true`.
   4. `handle_root_flags(ps)` (`:1415`, body `src/picom.c:569-580`) — **must** precede
      `refresh_windows` (it may `configure_root`, which releases images).
   5. `refresh_windows(ps)` (`:1419`, body `:1371-1375`) — `win_process_update_flags` for every
      managed window (window mapping, property updates).
   6. `xcb_get_input_focus` → if `!ps->active_win` or the focus moved, `recheck_focus(ps)`.
   7. `refresh_images(ps)` (`:1431`, body `:1377-1381`) — `win_process_image_flags` for every
      managed window (re-bind stale pixmaps/masks/shadows).
   8. `xcb_ungrab_server_checked` (`:1433`), `ps->server_grabbed = false`,
      `ps->pending_updates = false` (`:1439-1440`).
2. If `ps->first_frame`: `win_skip_fading` on every window
   (`win_stack_foreach_managed_safe`) — avoids rendering windows whose pixmaps don't exist yet
   (`src/picom.c:1447-1460`; the `win_skip_fading` call is at `:1458`).
3. `bool was_redirected = ps->redirected;` (`:1468`) then
   **`bottom = paint_preprocess(ps, &fade_running, &animation_running)`** (`:1469`).
4. If `!was_redirected && ps->redirected` (i.e. `paint_preprocess` just called
   `redirect_start`): **tail-recurse into `draw_callback_impl`** and return
   (`:1471-1480`) — so the flags set by `initialize_backend` get processed before rendering.
5. Start/stop `ps->fade_timer` per `fade_running`, with timeout `fade_timeout(ps)`
   (`:1481-1489`).
6. Start/stop `ps->animation_timer` per `animation_running`, with timeout `0`
   (`:1490-1496`).
7. If `ps->redirected`: **`paint_all_new(ps, bottom, false)`**; then
   `ps->first_frame = false` (`:1498-1508`).
8. If `!fade_running`: `ps->fade_time = 0`. If `!animation_running`: `ps->animation_time = 0`
   (`:1510-1515`).
9. `ps->redraw_needed = false` (`:1521`).

### E.4 Order inside `paint_preprocess` (`src/picom.c:582-993`)

1. `*fade_running = *animation_running = false`; `now = get_time_ms()`.
2. Fade step count: `steps = (now - ps->fade_time) / ps->o.fade_delta`; advance `ps->fade_time` by
   `steps * fade_delta` (`:591-601`).
3. `delta_secs = (now - ps->animation_time) / 1000` (`:603-606`).
4. **First pass, top→bottom (`win_stack_foreach_managed_safe`)** (`:608-807`): for each window —
   spring-integrate the animation (stiffness/dampening/mass from the config, per-window
   velocities), write the interpolated `w->g`, add damage for the old and new rects, call
   `win_on_win_size_change` + reset `bounding_shape` + `win_process_image_flags` when the size
   changed, snap `animation_progress` to 1 when ≥ 0.999999999 (and then
   `w->opacity = win_calc_opacity_target(...)`); then `run_fade(ps, &w, steps)`; add damage if
   opacity changed; `win_check_fade_finished` (may free the window); finally
   `w->mode = win_calc_mode(w)` (`:801`) and invalidate `reg_ignore` if the mode changed.
5. `if (animation_running) ps->animation_time = now;` (`:810-811`) — note it tests the *pointer*
   `animation_running`, which is always non-NULL, so `animation_time` is updated
   unconditionally. A fork bug; reproduce it bit-for-bit or fix it deliberately.
6. **Second pass, top→bottom** (`:816-957`): decide `to_paint` (unmapped / never damaged /
   off-screen / zero opacity without blur / image error), damage on `to_paint` transitions,
   compute `w->shadow_opacity`, accumulate `last_reg_ignore` (subtracting corners via
   `win_get_bounding_shape_global_without_corners_by_val` for `WMODE_SOLID`, or the frameless
   region for `WMODE_FRAME_TRANS`), evaluate the **unredirect conditions** (§C.3), link
   `w->prev_trans = bottom` and assign `w->stacking_rank` (0 = topmost, increasing downward), and
   update `is_highest`.
7. The `unredir_possible` resolution and `unredirect()` / `redirect_start()` call (§C.3).
8. Return `bottom` — the **lowest** painted window; `paint_all_new` walks `t → prev_trans` upward.
