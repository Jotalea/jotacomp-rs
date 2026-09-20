# jotacomp — GL/GLX "new backend" behavioral reference

Scope: the **new** (experimental) backend only — `src/backend/gl/glx.c`, `src/backend/gl/gl_common.c`,
`src/backend/gl/shaders.c`, plus the generic driver `src/backend/backend.c` and the shared image
helpers in `src/backend/backend_common.c`. `src/opengl.c` / `src/render.c` are the *legacy* backend
(`ps->o.legacy_backends == true`) and are **not** used in this configuration; they are only referenced
below where they define a shared constant or explain why something is *not* done.

Configuration assumed in effect:

| option | value | where the default/parse lives |
|---|---|---|
| `backend` | `glx` → `BKEND_GLX` → `glx_ops` | `src/backend/backend.c:18-22` |
| `experimental-backends` | true → `ps->o.legacy_backends == false` | `src/picom.c:438` (`initialize_backend`) |
| `vsync` | true | `src/backend/gl/glx.c:350-356` |
| `shadow` | false → `w->shadow == false` for every window | shadow branch `src/backend/backend.c:334-369` never taken |
| `blur-method` | `BLUR_METHOD_NONE` (default) | `src/config.c:524` |
| `corner-radius` | 16 | `src/config.c:500` default 0; `src/win.c:1312-1323` copies `ps->o.corner_radius` into `w->corner_radius` |
| `use-damage` | **true** (default) | `src/config.c:492` `.use_damage = true,` |
| dithering | not configurable here; the present shader used is `dummy_frag`, **not** `present_frag` | `src/backend/gl/gl_common.c:885-887` |
| custom shaders | none → every window uses `gd->default_shader` | `src/backend/gl/gl_common.c:371-374` |

Two fork-specific API changes matter a lot and are documented in detail in §4:

1. `backend_operations::compose` gained a trailing `bool lerp` parameter
   (`src/backend/backend.h:182-184`).
2. The `mask_dst` parameter is **overloaded**: for window/root composition it is not a mask origin
   at all, it carries the *destination bottom-right corner* so that the backend can rescale the
   texture (`src/backend/backend.c:63-64`, `266-267`, `226-228`).

---

## 1. GLX context creation (`glx_init`)

### 1.1 Entry, extension bootstrap, target drawable

`glx_init` — `src/backend/gl/glx.c:234-371`.

```c
static backend_t *glx_init(session_t *ps) {
	bool success = false;
	glxext_init(ps->dpy, ps->scr);
	auto gd = ccalloc(1, struct _glx_data);
	init_backend_base(&gd->gl.base, ps);

	gd->display = ps->dpy;
	gd->screen = ps->scr;
	gd->target_win = session_get_target_window(ps);
```
(`src/backend/gl/glx.c:234-242`)

`init_backend_base` (`src/backend/backend_common.c:506-512`, declared `backend_common.h:78`) copies
`ps->c`, `ps->loop`, `ps->root`, sets `busy = false` and `ops = NULL`. `ops` is filled in by the
caller: `ps->backend_data->ops = backend_list[ps->o.backend];` (`src/picom.c:448`).

**The drawable is the Composite overlay window when it exists, otherwise the root window:**

```c
xcb_window_t session_get_target_window(session_t *ps) {
	return ps->overlay != XCB_NONE ? ps->overlay : ps->root;
}
```
(`src/picom.c:1226-1228`; the same expression is inlined at `src/common.h:451`)

`init_overlay` (`src/picom.c:1182-1223`) acquires it with
`xcb_composite_get_overlay_window(ps->c, ps->root)`, then:
* sets an **empty bounding shape** — `xcb_shape_mask(XCB_SHAPE_SO_SET, XCB_SHAPE_SK_BOUNDING, overlay, 0,0, 0)` (`:1194-1195`),
* sets an **empty input shape** — `xcb_shape_rectangles(XCB_SHAPE_SO_SET, XCB_SHAPE_SK_INPUT, UNSORTED, overlay, 0,0, 0, NULL)` (`:1200-1202`),
* selects `XCB_EVENT_MASK_EXPOSURE` on it (`:1208-1209`),
* **unmaps** it; it is mapped again only in `redirect_start` (`src/picom.c:1216`, `1250-1252`).

`glXMakeCurrent` uses that window directly as the `GLXDrawable` — there is no `glXCreateWindow`
/ GLXWindow indirection:

```c
	// Attach GLX context
	GLXDrawable tgt = gd->target_win;
	if (!glXMakeCurrent(ps->dpy, tgt, gd->ctx)) {
		log_error("Failed to attach GLX context.");
		goto end;
	}
```
(`src/backend/gl/glx.c:335-340`)

### 1.2 Sanity checks on the root visual

`ps->vis` is the root window's visual. `XGetVisualInfo(ps->dpy, VisualIDMask, &vreq, &nitems)`
(`glx.c:254-255`) turns it into an `XVisualInfo*`, then four `glXGetConfig` checks, each fatal
(`glx.c:262-281`):

| attribute | requirement | line |
|---|---|---|
| `GLX_USE_GL` | non-zero ("Root visual is not a GL visual.") | 263 |
| `GLX_STENCIL_SIZE` | non-zero ("Root visual lacks stencil buffer.") | 268 |
| `GLX_DOUBLEBUFFER` | non-zero ("Root visual is not a double buffered GL visual.") | 273 |
| `GLX_RGBA` | non-zero ("Root visual is a color index visual, not supported") | 278 |

### 1.3 Required GLX extensions

Checked in `glx_init` (fatal):
```c
	if (!glxext.has_GLX_EXT_texture_from_pixmap) { ... goto end; }   // glx.c:283-286
	if (!glxext.has_GLX_ARB_create_context)      { ... goto end; }   // glx.c:288-291
```

All extensions probed, in `glxext_init` (`src/backend/gl/glx.c:606-657`):

```c
	check_ext(GLX_SGI_video_sync);
	check_ext(GLX_SGI_swap_control);
	check_ext(GLX_OML_sync_control);
	check_ext(GLX_MESA_swap_control);
	check_ext(GLX_EXT_swap_control);
	check_ext(GLX_EXT_texture_from_pixmap);
	check_ext(GLX_ARB_create_context);
	check_ext(GLX_EXT_buffer_age);
	check_ext(GLX_ARB_create_context_robustness);
#ifdef GLX_MESA_query_renderer
	check_ext(GLX_MESA_query_renderer);
#endif
```
(`glx.c:612-623`)

`check_ext(name)` expands to `glxext.has_##name = glx_has_extension(dpy, screen, #name)`
(`glx.c:611`). `glx_has_extension` (`glx.c:559-588`) does exact token matching over
`glXQueryExtensionsString(dpy, screen)` splitting on `' '`.

Then every function pointer is resolved with `glXGetProcAddress` and, if any lookup for a
feature fails, the corresponding `has_*` flag is cleared (`glx.c:626-656`). Pointers resolved:
`glXGetVideoSyncSGI`, `glXWaitVideoSyncSGI`, `glXSwapIntervalEXT`, `glXSwapIntervalMESA`,
`glXSwapIntervalSGI`, `glXWaitForMscOML`, `glXGetSyncValuesOML`, `glXBindTexImageEXT`,
`glXReleaseTexImageEXT`, `glXCreateContextAttribsARB`, `glXQueryCurrentRendererIntegerMESA`
(`glx.c:591-604`).

Note: **`GLX_SGI_video_sync` and `GLX_OML_sync_control` are probed but never used by the new
backend** — they are legacy-backend vsync paths (`src/vsync.c`, `src/render.c`).

### 1.4 FBConfig used for the *context*

Not `glx_find_fbconfig`. `glx_init` enumerates **all** FBConfigs and picks the first whose
`GLX_VISUAL_ID` equals the root visual's id:

```c
	int ncfgs;
	GLXFBConfig *cfg = glXGetFBConfigs(gd->display, gd->screen, &ncfgs);
	bool found = false;
	for (int i = 0; i < ncfgs; i++) {
		int visualid;
		glXGetFBConfigAttribChecked(gd->display, cfg[i], GLX_VISUAL_ID, &visualid);
		if ((VisualID)visualid != pvis->visualid) {
			continue;
		}

		int *attributes = (int[]){GLX_CONTEXT_MAJOR_VERSION_ARB,
		                          3,
		                          GLX_CONTEXT_MINOR_VERSION_ARB,
		                          3,
		                          GLX_CONTEXT_PROFILE_MASK_ARB,
		                          GLX_CONTEXT_CORE_PROFILE_BIT_ARB,
		                          0,
		                          0,
		                          0};
		if (glxext.has_GLX_ARB_create_context_robustness) {
			attributes[6] = GLX_CONTEXT_RESET_NOTIFICATION_STRATEGY_ARB;
			attributes[7] = GLX_LOSE_CONTEXT_ON_RESET_ARB;
		}

		gd->ctx = glXCreateContextAttribsARB(ps->dpy, cfg[i], 0, true, attributes);
		free(cfg);
		...
	}
```
(`src/backend/gl/glx.c:295-328`)

So: **OpenGL 3.3 core profile, direct rendering (`direct = true`), no share context**, and with
robustness available, `GLX_CONTEXT_RESET_NOTIFICATION_STRATEGY_ARB = GLX_LOSE_CONTEXT_ON_RESET_ARB`.
No `GLX_CONTEXT_FLAGS_ARB` (no debug, no forward-compatible flag). The attribute array is
9 ints so the terminating `0` survives whether or not the robustness pair is written.

Note the `free(cfg)` is inside the loop, immediately after the successful
`glXCreateContextAttribsARB`, and the loop `break`s right after (`glx.c:319-327`).

### 1.5 `glx_find_fbconfig` — FBConfig for *pixmaps* (texture-from-pixmap)

`src/backend/gl/glx.c:59-158`. Called once per `glx_bind_pixmap` (`glx.c:403`) with the
pixmap's `struct xvisual_info`.

`struct xvisual_info` (`src/x.h:43-56`) is produced by `x_get_visual_info` (`src/x.c:751-777`):
`red/green/blue/alpha_size = popcntul(pictfmt->direct.*_mask)` of the visual's XRender
pictform, plus `visual_depth = x_get_visual_depth(c, visual)` (`src/x.c:264-280`, walks
`xcb_screen_allowed_depths_iterator`) and the `visual` id itself. Non-`DirectColor` visuals and
unknown visuals return `{-1,-1,-1,-1,-1,0}`.

**Requested attributes (verbatim):**

```c
	GLXFBConfig *cfg =
	    glXChooseFBConfig(dpy, screen, (int[]){
	                          GLX_RENDER_TYPE, GLX_RGBA_BIT,
	                          GLX_DRAWABLE_TYPE, GLX_PIXMAP_BIT,
	                          GLX_X_VISUAL_TYPE, GLX_TRUE_COLOR,
	                          GLX_X_RENDERABLE, true,
	                          GLX_FRAMEBUFFER_SRGB_CAPABLE_EXT, (GLint)GLX_DONT_CARE,
	                          GLX_BUFFER_SIZE, m.red_size + m.green_size +
	                                           m.blue_size + m.alpha_size,
	                          GLX_RED_SIZE, m.red_size,
	                          GLX_BLUE_SIZE, m.blue_size,
	                          GLX_GREEN_SIZE, m.green_size,
	                          GLX_ALPHA_SIZE, m.alpha_size,
	                          GLX_STENCIL_SIZE, 0,
	                          GLX_DEPTH_SIZE, 0,
	                          0
	                      }, &ncfg);
```
(`glx.c:65-81`)

**Selection loop** (`glx.c:88-146`) — the returned list is *not* trusted; each candidate is
re-queried and scored. `glXGetFBConfigAttribChecked(a,b,attr,c)` is a macro that `continue`s the
enclosing loop if the query fails (`glx.c:51-57`).

Cost function and filters, in order:

```c
		int depthbuf, stencil, doublebuf, bufsize;
		... GLX_BUFFER_SIZE, GLX_DEPTH_SIZE, GLX_STENCIL_SIZE, GLX_DOUBLEBUFFER ...
		if (depthbuf + stencil + bufsize * (doublebuf + 1) >= min_cost) {
			continue;
		}
```
(`glx.c:89-96`) — i.e. **strictly lower cost wins**; the first acceptable config sets `min_cost`
(`glx.c:145`), so ties keep the earlier config.

```c
		int red, green, blue;
		...
		if (red != m.red_size || green != m.green_size || blue != m.blue_size) {
			// Color size doesn't match, this cannot work
			continue;
		}
```
(`glx.c:97-104`) — note **alpha size is not re-checked** here.

```c
		int rgb, rgba;
		glXGetFBConfigAttribChecked(dpy, cfg[i], GLX_BIND_TO_TEXTURE_RGB_EXT, &rgb);
		glXGetFBConfigAttribChecked(dpy, cfg[i], GLX_BIND_TO_TEXTURE_RGBA_EXT, &rgba);
		if (!rgb && !rgba) {
			log_info("FBConfig is neither RGBA nor RGB, we cannot "
			         "handle this setup.");
			continue;
		}
```
(`glx.c:106-113`)

**Visual-depth cross-check** — the FBConfig's own depth is ignored; what must match is the depth
of the X visual the FBConfig reports:

```c
		int visual;
		glXGetFBConfigAttribChecked(dpy, cfg[i], GLX_VISUAL_ID, &visual);
		if (m.visual_depth != -1 &&
		    x_get_visual_depth(XGetXCBConnection(dpy), (xcb_visualid_t)visual) !=
		        m.visual_depth) {
			// FBConfig and the correspondent X Visual might not have the same
			// depth. (e.g. 32 bit FBConfig with a 24 bit Visual). This is
			// quite common, seen in both open source and proprietary drivers.
			//
			// If the FBConfig has a matching depth but its visual doesn't, we
			// still cannot use it.
			continue;
		}
```
(`glx.c:115-127`)

**Texture format selection (depth 24 vs 32 is expressed through `alpha_size`):**

```c
		// Prefer the texture format with matching alpha, with the other one as
		// fallback
		if (m.alpha_size) {
			texture_fmt = rgba ? GLX_TEXTURE_FORMAT_RGBA_EXT
			                   : GLX_TEXTURE_FORMAT_RGB_EXT;
		} else {
			texture_fmt =
			    rgb ? GLX_TEXTURE_FORMAT_RGB_EXT : GLX_TEXTURE_FORMAT_RGBA_EXT;
		}
```
(`glx.c:137-144`)

So a depth-32 ARGB visual (`alpha_size == 8`) → `GLX_TEXTURE_FORMAT_RGBA_EXT` when the config
advertises `GLX_BIND_TO_TEXTURE_RGBA_EXT`; a depth-24 visual (`alpha_size == 0`) →
`GLX_TEXTURE_FORMAT_RGB_EXT`.

Also captured for the winning config: `GLX_BIND_TO_TEXTURE_TARGETS_EXT` → `texture_tgts`, and
`GLX_Y_INVERTED_EXT` → `y_inverted` (`glx.c:132-134`). Result struct
(`src/backend/gl/glx.h:23-28`):

```c
struct glx_fbconfig_info {
	GLXFBConfig cfg;
	int texture_tgts;
	int texture_fmt;
	int y_inverted;
};
```

`struct glx_fbconfig_criteria` in `glx.h:30-41` is dead code — `glx_find_fbconfig` takes
`struct xvisual_info`.

Returns `NULL` if nothing matched (`glx.c:148-150`). The caller `malloc`s a fresh
`glx_fbconfig_info` per call and frees it after use, so **the FBConfig lookup is repeated for
every pixmap bind** (no caching).

### 1.6 `gl_init` and vsync

```c
	if (!gl_init(&gd->gl, ps)) {
		log_error("Failed to setup OpenGL");
		goto end;
	}

	gd->gl.decouple_texture_user_data = glx_decouple_user_data;
	gd->gl.release_user_data = glx_release_image;

	if (ps->o.vsync) {
		if (!glx_set_swap_interval(1, ps->dpy, tgt)) {
			log_error("Failed to enable vsync.");
		}
	} else {
		glx_set_swap_interval(0, ps->dpy, tgt);
	}
```
(`glx.c:342-356`)

`glx_set_swap_interval` tries, in order, MESA → SGI → EXT (`glx.c:215-229`):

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

With `vsync = true` the interval is **1**. A failure is logged but non-fatal.

On any failure path `glx_init` calls `glx_deinit(&gd->gl.base)` and returns `NULL`
(`glx.c:365-368`).

### 1.7 Present / swap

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
(`glx.c:467-474`)

So per frame: blit the damaged rects of `back_texture` into the default framebuffer
(`gl_present`, §3.5), then `glXSwapBuffers` on the overlay/root drawable, then `glFinish()`
**unless** the GL vendor string is exactly `"NVIDIA Corporation"` (`gl_common.c:946-953`).

`gl_present` itself does no swap and no flush (`gl_common.c:1110-1160`).

**`glXWaitX` / `glXWaitGL`: never called by the new backend.** The only `glXWaitX` calls are in
the legacy renderer — `src/render.c:831`, `855`, `863`, `877` — paired with
`glFinish()`/`glFlush()` chosen by `ps->o.vsync_use_glfinish` (`src/config.h:125`). The new
backend's only synchronization is the `glFinish()` above plus the optional XSync fence
(`xrender_sync_fence`, `src/backend/backend.c:134-143`).

### 1.8 Buffer age

```c
static int glx_buffer_age(backend_t *base) {
	if (!glxext.has_GLX_EXT_buffer_age) {
		return -1;
	}

	struct _glx_data *gd = (void *)base;
	unsigned int val;
	glXQueryDrawable(gd->display, gd->target_win, GLX_BACK_BUFFER_AGE_EXT, &val);
	return (int)val ?: -1;
}
```
(`glx.c:476-485`) — age 0 is normalized to `-1` (= "buffer content unusable").

`glx_ops.max_buffer_age = 5, // Why?` (`glx.c:553`). This is the size of the damage ring:
`ps->ndamage = ps->backend_data->ops->max_buffer_age;` (`src/picom.c:1270`).

### 1.9 `glx_ops` vtable (verbatim)

```c
struct backend_operations glx_ops = {
    .init = glx_init,
    .deinit = glx_deinit,
    .bind_pixmap = glx_bind_pixmap,
    .release_image = gl_release_image,
    .compose = gl_compose,
    .image_op = gl_image_op,
    .set_image_property = gl_set_image_property,
    .clone_image = default_clone_image,
    .blur = gl_blur,
    .is_image_transparent = default_is_image_transparent,
    .present = glx_present,
    .buffer_age = glx_buffer_age,
    .create_shadow_context = gl_create_shadow_context,
    .destroy_shadow_context = gl_destroy_shadow_context,
    .render_shadow = backend_render_shadow_from_mask,
    .shadow_from_mask = gl_shadow_from_mask,
    .make_mask = gl_make_mask,
    .fill = gl_fill,
    .create_blur_context = gl_create_blur_context,
    .destroy_blur_context = gl_destroy_blur_context,
    .get_blur_size = gl_get_blur_size,
    .diagnostics = glx_diagnostics,
    .device_status = gl_device_status,
    .create_shader = gl_create_window_shader,
    .destroy_shader = gl_destroy_window_shader,
    .get_shader_attributes = gl_get_shader_attributes,
    .max_buffer_age = 5,        // Why?
};
```
(`glx.c:526-554`)

`.prepare`, `.root_change`, `.pause`, `.resume`, `.detect_driver`, `._compose` are **NULL** —
so `paint_all_new`'s `if (ps->backend_data->ops->prepare)` (`backend.c:221`) is a no-op, and a
root geometry change tears down and re-creates the whole backend (`src/picom.c:540-564`;
`gl_resize` is only ever called from inside `gl_init`, `gl_common.c:927`).

### 1.10 Teardown

```c
void glx_deinit(backend_t *base) {
	struct _glx_data *gd = (void *)base;

	gl_deinit(&gd->gl);

	// Destroy GLX context
	if (gd->ctx) {
		glXMakeCurrent(gd->display, None, NULL);
		glXDestroyContext(gd->display, gd->ctx);
		gd->ctx = 0;
	}

	free(gd);
}
```
(`glx.c:192-205`)

`gl_deinit` removes the TLS log target and destroys `default_shader` only
(`gl_common.c:961-973`) — `back_fbo`, `back_texture`, `default_mask_texture`, `fill_shader`,
`present_prog`, `shadow_shader`, `brightness_shader` are leaked; the context destruction
reclaims them.

---

## 2. Texture-from-pixmap (`glx_bind_pixmap` / `glx_release_image`)

### 2.1 `glx_bind_pixmap`

`src/backend/gl/glx.c:373-465`. Called from `win_bind_pixmap` (`src/win.c:335-357`) with
`x_get_visual_info(b->c, w->a.visual)` and `owned = true` for a pixmap obtained from
`xcb_composite_name_window_pixmap`; and from `root_damaged` (`src/picom.c:1012-1013`) with
`x_get_visual_info(ps->c, ps->vis)` and `owned = false`.

Validation first:

```c
	if (fmt.visual_depth > OPENGL_MAX_DEPTH) { ... return false; }   // glx.c:378-382
	if (fmt.visual_depth < 0)                { ... return false; }   // glx.c:384-387
```
`#define OPENGL_MAX_DEPTH 32` (`src/common.h:73`). (Both error paths `return false`, i.e. NULL,
from a `void*` function.)

Size comes from an X round-trip, **not** from the caller:

```c
	auto r = xcb_get_geometry_reply(base->c, xcb_get_geometry(base->c, pixmap), NULL);
	if (!r) { log_error("Invalid pixmap %#010x", pixmap); return NULL; }

	log_trace("Binding pixmap %#010x", pixmap);
	auto wd = default_new_backend_image(r->width, r->height);
	auto inner = ccalloc(1, struct gl_texture);
	inner->width = r->width;
	inner->height = r->height;
	wd->inner = (struct backend_image_inner_base *)inner;
	free(r);
```
(`glx.c:389-401`)

Texture target must include `GL_TEXTURE_2D`:

```c
	if (!(fbcfg->texture_tgts & GLX_TEXTURE_2D_BIT_EXT)) {
		log_error("Cannot bind pixmap to GL_TEXTURE_2D, giving up");
		goto err;
	}
```
(`glx.c:412-415`) — `GL_TEXTURE_RECTANGLE` / NPOT fallbacks from the legacy backend are gone.

**Full `glXCreatePixmap` attribute list (verbatim):**

```c
	GLint attrs[] = {
	    GLX_TEXTURE_FORMAT_EXT,
	    fbcfg->texture_fmt,
	    GLX_TEXTURE_TARGET_EXT,
	    GLX_TEXTURE_2D_EXT,
	    0,
	};

	inner->y_inverted = fbcfg->y_inverted;

	glxpixmap = cmalloc(struct _glx_pixmap);
	glxpixmap->pixmap = pixmap;
	glxpixmap->glpixmap = glXCreatePixmap(gd->display, fbcfg->cfg, pixmap, attrs);
	glxpixmap->owned = owned;
	free(fbcfg);
```
(`glx.c:420-434`)

Only two attributes are set: `GLX_TEXTURE_FORMAT_EXT` (RGB or RGBA per §1.5) and
`GLX_TEXTURE_TARGET_EXT = GLX_TEXTURE_2D_EXT`. **No** `GLX_MIPMAP_TEXTURE_EXT.**

Then the texture object and the actual bind:

```c
	// Create texture
	inner->user_data = glxpixmap;
	inner->texture = gl_new_texture(GL_TEXTURE_2D);
	inner->has_alpha = fmt.alpha_size != 0;
	wd->inner->refcount = 1;
	glBindTexture(GL_TEXTURE_2D, inner->texture);
	glXBindTexImageEXT(gd->display, glxpixmap->glpixmap, GLX_FRONT_LEFT_EXT, NULL);
	glBindTexture(GL_TEXTURE_2D, 0);

	gl_check_err();
	return wd;
```
(`glx.c:443-453`)

`gl_new_texture(GL_TEXTURE_2D)` (`gl_common.c:975-991`) sets, before the bind:

```c
	glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
	glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_REPEAT);
	glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_REPEAT);
```

`GL_NEAREST` + `GL_REPEAT` matters: window textures are **never** linearly filtered, and the
`IMAGE_PROPERTY_EFFECTIVE_SIZE` "tiling" semantics (`backend_common.c` comment "texture is
already set to repeat, so nothing else we need to do") depend on `GL_REPEAT`.

`glXBindTexImageEXT(..., GLX_FRONT_LEFT_EXT, NULL)` — buffer is the front-left buffer,
`attrib_list` is NULL. **It is called exactly once, at bind time**, not per frame. Content updates
arrive because the GLXPixmap is backed by the same X pixmap (implementation-defined but what
picom relies on; there is no re-bind loop anywhere in the new backend).

Error path (`glx.c:454-464`): destroy the glpixmap, free it, `xcb_free_pixmap` if `owned`,
`free(wd)` (note: `inner` is leaked here).

### 2.2 `glx_release_image` (the `release_user_data` hook)

```c
static void glx_release_image(backend_t *base, struct gl_texture *tex) {
	struct _glx_data *gd = (void *)base;

	struct _glx_pixmap *p = tex->user_data;
	// Release binding
	if (p->glpixmap && tex->texture) {
		glBindTexture(GL_TEXTURE_2D, tex->texture);
		glXReleaseTexImageEXT(gd->display, p->glpixmap, GLX_FRONT_LEFT_EXT);
		glBindTexture(GL_TEXTURE_2D, 0);
	}

	// Free GLX Pixmap
	if (p->glpixmap) {
		glXDestroyPixmap(gd->display, p->glpixmap);
		p->glpixmap = 0;
	}

	if (p->owned) {
		xcb_free_pixmap(base->c, p->pixmap);
		p->pixmap = XCB_NONE;
	}

	free(p);
	tex->user_data = NULL;
}
```
(`glx.c:163-187`)

Call chain: `gl_release_image` (`gl_common.c:761-770`) decrements `inner->refcount`; at zero it
calls `gl_release_image_inner` (`gl_common.c:748-759`) which calls
`gd->release_user_data(base, inner)` (= `glx_release_image`), then
`glDeleteTextures(1, &inner->texture)`, `glDeleteTextures(2, inner->auxiliary_texture)`,
`free(inner)`. So **`glXReleaseTexImageEXT` happens only when the last reference to the
`gl_texture` goes away**, never between frames.

The decouple hook makes a *fresh, empty* `_glx_pixmap` for the copy:

```c
static void *glx_decouple_user_data(backend_t *base attr_unused, void *ud attr_unused) {
	auto ret = cmalloc(struct _glx_pixmap);
	ret->owned = false;
	ret->glpixmap = 0;
	ret->pixmap = 0;
	return ret;
}
```
(`glx.c:207-213`)

### 2.3 Backend-private structs

```c
struct _glx_pixmap {
	GLXPixmap glpixmap;
	xcb_pixmap_t pixmap;
	bool owned;
};

struct _glx_data {
	struct gl_data gl;
	Display *display;
	int screen;
	xcb_window_t target_win;
	GLXContext ctx;
};
```
(`glx.c:37-49`) — `struct gl_data` is the **first** member, so `backend_t*`, `struct gl_data*`
and `struct _glx_data*` are all the same address (the casts `(struct gl_data *)base` throughout
`gl_common.c` rely on `gl_data.base` being first too, `gl_common.h:94-95`).

```c
/// @brief Wrapper of a binded GLX texture.
struct gl_texture {
	int refcount;
	bool has_alpha;
	GLuint texture;
	int width, height;
	bool y_inverted;

	// Textures for auxiliary uses.
	GLuint auxiliary_texture[2];
	gl_win_shader_t *shader;
	void *user_data;
};
```
(`src/backend/gl/gl_common.h:81-92`)

`refcount` and `has_alpha` must stay first — they alias `struct backend_image_inner_base`
(`backend_common.h:29-32`).

### 2.4 `y_inverted` handling

`inner->y_inverted = fbcfg->y_inverted` (`glx.c:428`), i.e. straight from
`GLX_Y_INVERTED_EXT`. It is consumed **only** in `x_rect_to_coords`:

```c
		// X pixmaps might be Y inverted, invert the texture coordinates
		if (y_inverted) {
			texture_y1 = texture_height - texture_y1;
			texture_y2 = texture_height - texture_y2;
		}
```
(`gl_common.c:513-517`)

Textures created by the backend itself always set `y_inverted = true` — `gl_make_mask`
(`gl_common.c:721`), `gl_image_decouple` (`gl_common.c:1003`), `gl_shadow_from_mask`
(`gl_common.c:1235`) — and `_gl_compose` carries this FIXME:

```c
	// FIXME(yshui) breaks when `mask` and `img` doesn't have the same y_inverted
	//              value. but we don't ever hit this problem because all of our
	//              images and masks are y_inverted.
```
(`gl_common.c:354-356`)

---

## 3. `gl_init` — GL state, back buffer, shader programs

`src/backend/gl/gl_common.c:811-959`.

### 3.1 Fixed GL state

```c
	// Initialize GLX data structure
	glDisable(GL_DEPTH_TEST);
	glDepthMask(GL_FALSE);

	glEnable(GL_BLEND);
	// X pixmap is in premultiplied alpha, so we might just as well use it too.
	// Thanks to derhass for help.
	glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);

	// Initialize stencil buffer
	glDisable(GL_STENCIL_TEST);
	glStencilMask(0x1);
	glStencilFunc(GL_EQUAL, 0x1, 0x1);
```
(`gl_common.c:812-824`)

`(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)` = premultiplied-alpha "over". Two helpers temporarily change
it and **must restore it**: `gl_make_mask` uses `(GL_ONE, GL_ZERO)` then restores
(`gl_common.c:733`, `742`); `gl_image_apply_alpha` uses `(GL_ZERO, GL_CONSTANT_ALPHA)` +
`glBlendColor(0,0,0,alpha)` then restores (`gl_common.c:1095-1096`, `1105`).

Stencil is configured but `GL_STENCIL_TEST` stays disabled — the new backend never uses it
(despite `glx_init` requiring a stencil buffer on the root visual, §1.2).

Nothing enables `GL_FRAMEBUFFER_SRGB`, `GL_SCISSOR_TEST`, `GL_CULL_FACE` or
`GL_MULTISAMPLE`; winding order is irrelevant (no culling).

### 3.2 Viewport and projection — the "max viewport" trick

```c
	// Set gl viewport to the maximum supported size so we won't have to worry about
	// it later on when the screen is resized. The corresponding projection matrix can
	// be set now and won't have to be updated. Since fragments outside the target
	// buffer are skipped anyways, this should have no impact on performance.
	GLint viewport_dimensions[2];
	glGetIntegerv(GL_MAX_VIEWPORT_DIMS, viewport_dimensions);
	glViewport(0, 0, viewport_dimensions[0], viewport_dimensions[1]);

	// Clear screen
	glClearColor(0.0F, 0.0F, 0.0F, 1.0F);
	glClear(GL_COLOR_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
```
(`gl_common.c:826-836`)

The projection matrix (identical text appears twice — `gl_common.c:789-792` in
`gl_create_window_shader` and `gl_common.c:873-876` in `gl_init`):

```c
	// Set projection matrix to gl viewport dimensions so we can use screen
	// coordinates for all vertices
	// Note: OpenGL matrices are column major
	GLfloat projection_matrix[4][4] = {{2.0F / (GLfloat)viewport_dimensions[0], 0, 0, 0},
	                                   {0, 2.0F / (GLfloat)viewport_dimensions[1], 0, 0},
	                                   {0, 0, 0, 0},
	                                   {-1, -1, 0, 1}};
```

Uploaded with `glUniformMatrix4fv(pml, 1, false, projection_matrix[0])` — `transpose = false`,
and the C array `projection_matrix[col][row]`, so the columns are:

| column | value |
|---|---|
| 0 | `(2/VPw, 0, 0, 0)` |
| 1 | `(0, 2/VPh, 0, 0)` |
| 2 | `(0, 0, 0, 0)` |
| 3 | `(-1, -1, 0, 1)` |

With `gl_Position = projection * vec4(coord, 0, scale)` and `scale` defaulting to `1.0`:
`clip = (2x/VPw - 1, 2y/VPh - 1, 0, 1)`. Because the viewport is exactly `VPw × VPh`, the
window coordinate equals the input pixel coordinate — an **identity pixel→pixel mapping with a
y-up origin at the bottom-left**. Column 2 being all-zero means the incoming `z` is discarded and
clip-space `z` is always 0.

`gl_resize` re-asserts the max-viewport invariant (`gl_common.c:628-643`):

```c
void gl_resize(struct gl_data *gd, int width, int height) {
	GLint viewport_dimensions[2];
	glGetIntegerv(GL_MAX_VIEWPORT_DIMS, viewport_dimensions);

	gd->height = height;
	gd->width = width;

	assert(viewport_dimensions[0] >= gd->width);
	assert(viewport_dimensions[1] >= gd->height);

	glBindTexture(GL_TEXTURE_2D, gd->back_texture);
	glTexImage2D(GL_TEXTURE_2D, 0, gd->back_format, width, height, 0, GL_BGR,
	             GL_UNSIGNED_BYTE, NULL);

	gl_check_err();
}
```

### 3.3 Back buffer FBO

```c
	glGenFramebuffers(1, &gd->back_fbo);
	glGenTextures(1, &gd->back_texture);
	if (!gd->back_fbo || !gd->back_texture) {
		log_error("Failed to generate a framebuffer object");
		return false;
	}

	glBindTexture(GL_TEXTURE_2D, gd->back_texture);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
	glBindTexture(GL_TEXTURE_2D, 0);
```
(`gl_common.c:838-850`) — note the back texture is `GL_LINEAR` / `GL_CLAMP_TO_EDGE`, unlike
`gl_new_texture`'s `GL_NEAREST` / `GL_REPEAT`.

Format negotiation, at the *end* of `gl_init` (`gl_common.c:921-939`):

```c
	// Set up the size and format of the back texture
	glBindFramebuffer(GL_DRAW_FRAMEBUFFER, gd->back_fbo);
	glDrawBuffer(GL_COLOR_ATTACHMENT0);
	const GLint *format = (const GLint[]){GL_RGB8, GL_RGBA8};
	for (int i = 0; i < 2; i++) {
		gd->back_format = format[i];
		gl_resize(gd, ps->root_width, ps->root_height);

		glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0,
		                       GL_TEXTURE_2D, gd->back_texture, 0);
		if (glCheckFramebufferStatus(GL_DRAW_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE) {
			log_info("Using back buffer format %#x", gd->back_format);
			break;
		}
	}
	if (!gl_check_fb_complete(GL_DRAW_FRAMEBUFFER)) {
		return false;
	}
	glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
```

`GL_RGB8` is tried first, `GL_RGBA8` as fallback. Upload always uses
`format = GL_BGR, type = GL_UNSIGNED_BYTE, data = NULL` (`gl_common.c:639-640`). Size is
`root_width × root_height`. `glDrawBuffer(GL_COLOR_ATTACHMENT0)` is set here while `back_fbo`
is bound — draw-buffer state is per-framebuffer, so `back_fbo` keeps it for the process
lifetime; the default framebuffer's draw buffer is restored to `GL_BACK` at the end of
`_gl_compose` (`gl_common.c:471`) and in `gl_average_texture_color` (`gl_common.c:331`).

**Consequence for the rewrite:** `back_format = GL_RGB8` in practice, so the back buffer has
**no alpha channel**. During `gl_present` the blend equation reads `src.a` as 1, which makes the
blit effectively a copy.

Default 1×1 white mask texture (used whenever `mask == NULL`):

```c
	gd->default_mask_texture = gl_new_texture(GL_TEXTURE_2D);
	if (!gd->default_mask_texture) { ... return false; }

	glBindTexture(GL_TEXTURE_2D, gd->default_mask_texture);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RED, 1, 1, 0, GL_RED, GL_UNSIGNED_BYTE,
	             (GLbyte[]){'\xff'});
	glBindTexture(GL_TEXTURE_2D, 0);
```
(`gl_common.c:852-861`)

### 3.4 The window shader program

`gd->default_shader = gl_create_window_shader(NULL, win_shader_default);` (`gl_common.c:864`).

```c
void *gl_create_window_shader(backend_t *backend_data attr_unused, const char *source) {
	auto win_shader = (gl_win_shader_t *)ccalloc(1, gl_win_shader_t);

	const char *vert_shaders[2] = {vertex_shader, NULL};
	const char *frag_shaders[4] = {win_shader_glsl, masking_glsl, source, NULL};

	if (!gl_win_shader_from_stringv(vert_shaders, frag_shaders, win_shader)) {
		free(win_shader);
		return NULL;
	}
	... projection matrix upload ...
	return win_shader;
}
```
(`gl_common.c:772-800`)

So the fragment stage is **three separate shader objects linked together**:
`win_shader_glsl` (has `main()` and `default_post_processing`, forward-declares
`window_shader()` and `mask_factor()`), `masking_glsl` (defines `mask_factor()`),
and the per-window "window shader" source (defines `window_shader()`; here
`win_shader_default`). `gl_create_program_from_strv` compiles each string as its own
`GL_VERTEX_SHADER`/`GL_FRAGMENT_SHADER` and links them (`gl_common.c:115-150`).

Uniform binding (`gl_win_shader_from_stringv`, `gl_common.c:594-623`):

```c
	// Get uniform addresses
	bind_uniform(ret, opacity);
	bind_uniform(ret, invert_color);
	bind_uniform(ret, tex);
	bind_uniform(ret, dim);
	bind_uniform(ret, brightness);
	bind_uniform(ret, max_brightness);
	bind_uniform(ret, corner_radius);
	bind_uniform(ret, border_width);
	bind_uniform(ret, time);

	bind_uniform(ret, mask_tex);
	bind_uniform(ret, mask_offset);
	bind_uniform(ret, mask_inverted);
	bind_uniform(ret, mask_corner_radius);
```

`bind_uniform(shader, u)` → `(shader)->uniform_##u = glGetUniformLocationChecked((shader)->prog, #u)`
(`gl_common.h:27-28`), which logs (`log_info`) and returns `-1` when absent.

**Every uniform, its type, and where its value comes from** (set in `_gl_compose`,
`gl_common.c:378-424`):

| uniform | GLSL type | value | source |
|---|---|---|---|
| `projection` | `mat4` | max-viewport ortho (§3.2) | set once at program creation, `gl_common.c:794-796` |
| `scale` | `float` (vertex, `= 1.0` default) | **never set** by the compose path → `1.0` | `shaders.c:176`; only `blur.c` uses `scale_loc` |
| `texorig` | `vec2` (vertex) | **never set** → `(0,0)` | `shaders.c:177` |
| `opacity` | `float` | `(float)img->opacity` | `gl_common.c:380` ← `IMAGE_PROPERTY_OPACITY` ← `w->opacity` (`backend.c:373-374`) |
| `invert_color` | `bool` | `img->color_inverted` (via `glUniform1i`) | `gl_common.c:383` ← `IMAGE_PROPERTY_INVERTED` |
| `tex` | `sampler2D` | `0` → texture unit `GL_TEXTURE0` = `inner->texture` | `gl_common.c:386`, bind at `435-436` |
| `dim` | `float` | `(float)img->dim` | `gl_common.c:389` ← `IMAGE_PROPERTY_DIM_LEVEL` |
| `brightness` | `sampler2D` | `1` → `GL_TEXTURE1` = 1×1 average-color texture, or **0** | `gl_common.c:392`, bind at `433-434` |
| `max_brightness` | `float` | `(float)img->max_brightness` | `gl_common.c:395` |
| `corner_radius` | `float` | `(float)img->corner_radius` | `gl_common.c:398` ← `IMAGE_PROPERTY_CORNER_RADIUS` ← `w->corner_radius` (`backend.c:375-377`) |
| `border_width` | `float` | `img->border_width`, **forced to 0 if `> img->corner_radius`** | `gl_common.c:400-406` |
| `time` | `float` | `ts.tv_sec*1000.0 + ts.tv_nsec/1.0e6` from `CLOCK_MONOTONIC` | `gl_common.c:407-412` |
| `mask_tex` | `sampler2D` | always `2` → `GL_TEXTURE2` | `gl_common.c:414`, bind at `426-427` |
| `mask_offset` | `vec2` | `(float)mask_offset.x, (float)mask_offset.y` | `gl_common.c:415-416`; see §4.3 — **this is `(widthb, heightb)`, not a mask origin** |
| `mask_inverted` | `bool` | `mask->color_inverted`, or `0` if `mask == NULL` | `gl_common.c:417-424` |
| `mask_corner_radius` | `float` | `mask->corner_radius`, or `0` if `mask == NULL` | `gl_common.c:417-424` |

Each of the first nine is guarded by `if (win_shader->uniform_X >= 0)`; `mask_tex`,
`mask_offset`, `mask_inverted`, `mask_corner_radius` are set **unconditionally** (a `-1`
location makes `glUniform*` a silent no-op that sets `GL_INVALID_OPERATION`).

`brightness`: unit 1 gets texture **0** (i.e. nothing) unless `img->max_brightness < 1.0`, in
which case `gl_average_texture_color` recursively halves the image down to 1×1 with the
brightness shader and returns a texture owned by `inner->auxiliary_texture[]`
(`gl_common.c:366-369`, `191-339`). With default `max_brightness == 1` this whole path is
skipped and `texelFetch(brightness, ivec2(0,0), 0)` reads from an unbound sampler → zeros →
`brightness == 0 <= max_brightness`, so the clamp branch is not taken.

`gl_get_shader_attributes` reports `SHADER_ATTRIBUTE_ANIMATED` iff the program has a `time`
uniform (`gl_common.c:802-809`); the default shader does not declare one.

`gl_destroy_window_shader` deletes the program and frees the struct (`gl_common.c:162-175`).

### 3.5 Fill shader, present program, shadow shader, brightness shader

```c
	gd->fill_shader.prog = gl_create_program_from_str(fill_vert, fill_frag);
	gd->fill_shader.color_loc = glGetUniformLocation(gd->fill_shader.prog, "color");
	int pml = glGetUniformLocationChecked(gd->fill_shader.prog, "projection");
	glUseProgram(gd->fill_shader.prog);
	glUniformMatrix4fv(pml, 1, false, projection_matrix[0]);
	glUseProgram(0);

	gd->present_prog = gl_create_program_from_strv(
	    (const char *[]){present_vertex_shader, NULL},
	    (const char *[]){dummy_frag, NULL});
	if (!gd->present_prog) {
		log_error("Failed to create the present shader");
		return false;
	}
	pml = glGetUniformLocationChecked(gd->present_prog, "projection");
	glUseProgram(gd->present_prog);
	glUniform1i(glGetUniformLocationChecked(gd->present_prog, "tex"), 0);
	glUniformMatrix4fv(pml, 1, false, projection_matrix[0]);
	glUseProgram(0);

	gd->shadow_shader.prog =
	    gl_create_program_from_str(present_vertex_shader, shadow_colorization_frag);
	gd->shadow_shader.uniform_color =
	    glGetUniformLocationChecked(gd->shadow_shader.prog, "color");
	pml = glGetUniformLocationChecked(gd->shadow_shader.prog, "projection");
	glUseProgram(gd->shadow_shader.prog);
	glUniform1i(glGetUniformLocationChecked(gd->shadow_shader.prog, "tex"), 0);
	glUniformMatrix4fv(pml, 1, false, projection_matrix[0]);
	glUseProgram(0);
	glBindFragDataLocation(gd->shadow_shader.prog, 0, "out_color");

	gd->brightness_shader.prog =
	    gl_create_program_from_str(interpolating_vert, interpolating_frag);
	if (!gd->brightness_shader.prog) { ... return false; }
	pml = glGetUniformLocationChecked(gd->brightness_shader.prog, "projection");
	glUseProgram(gd->brightness_shader.prog);
	glUniform1i(glGetUniformLocationChecked(gd->brightness_shader.prog, "tex"), 0);
	glUniformMatrix4fv(pml, 1, false, projection_matrix[0]);
	glUseProgram(0);
```
(`gl_common.c:878-919`)

Notes for a 1:1 port:
* the present program pairs `present_vertex_shader` with **`dummy_frag`** — `present_frag`
  (which calls `dither()`) and `dither_glsl` are **dead code in this build**;
* `glBindFragDataLocation` is called **after** `glLinkProgram` on `shadow_shader`, so it has no
  effect on that already-linked program (harmless: `out_color` is the only output);
* `present_vertex_shader` sets `texcoord = coord`, i.e. the *screen* pixel coordinate is used
  directly as the texel coordinate into `back_texture` — correct only because the back texture
  is exactly screen-sized and `gl_present` emits y-flipped screen rects;
* `shadow_shader` and `brightness_shader` are unreachable in this configuration (`shadow=false`,
  `max_brightness=1`) but are still created at init.

### 3.6 `gl_fill` (used for the background when there is no wallpaper)

```c
void gl_fill(backend_t *base, struct color c, const region_t *clip) {
	auto gd = (struct gl_data *)base;
	return _gl_fill(base, c, clip, gd->back_fbo, gd->height, true);
}
```
(`gl_common.c:709-712`)

`_gl_fill` (`gl_common.c:647-707`), `fill_vert_in_coord_loc = 0`, 8 GLint per rect (vertex only,
no texcoord), y-flipped because `y_inverted = true`:

```c
		GLint y1 = y_inverted ? height - rect[i].y2 : rect[i].y1,
		      y2 = y_inverted ? height - rect[i].y1 : rect[i].y2;
		memcpy(&coord[i * 8],
		       ((GLint[][2]){
		           {rect[i].x1, y1}, {rect[i].x2, y1},
		           {rect[i].x2, y2}, {rect[i].x1, y2}}),
		       sizeof(GLint[2]) * 4);
```
Indices per rect: `4i+0, 4i+1, 4i+2, 4i+2, 4i+3, 4i+0` (`gl_common.c:679-684`). Buffers are
`GL_STREAM_DRAW`; `glVertexAttribPointer(0, 2, GL_INT, GL_FALSE, sizeof(*coord)*2, 0)`;
draw is `glDrawElements(GL_TRIANGLES, nrects*6, GL_UNSIGNED_INT, NULL)` into `target`.

A **fresh VAO and two fresh BOs are generated and deleted on every call** (`gl_common.c:654-659`,
`700-702`) — the same pattern appears in `_gl_compose`, `gl_present`, `gl_image_decouple`,
`gl_average_texture_color` and `gl_shadow_from_mask`. A Rust port can hoist these, but the draw
ordering and state restoration must match.

### 3.7 `gl_present` — back buffer → screen

```c
void gl_present(backend_t *base, const region_t *region) {
	auto gd = (struct gl_data *)base;

	int nrects;
	const rect_t *rect = pixman_region32_rectangles((region_t *)region, &nrects);
	auto coord = ccalloc(nrects * 8, GLint);
	auto indices = ccalloc(nrects * 6, GLuint);
	for (int i = 0; i < nrects; i++) {
		memcpy(&coord[i * 8],
		       ((GLint[]){rect[i].x1, gd->height - rect[i].y2,
		                 rect[i].x2, gd->height - rect[i].y2,
		                 rect[i].x2, gd->height - rect[i].y1,
		                 rect[i].x1, gd->height - rect[i].y1}),
		       sizeof(GLint) * 8);

		GLuint u = (GLuint)(i * 4);
		memcpy(&indices[i * 6],
		       ((GLuint[]){u + 0, u + 1, u + 2, u + 2, u + 3, u + 0}),
		       sizeof(GLuint) * 6);
	}

	glUseProgram(gd->present_prog);
	glBindTexture(GL_TEXTURE_2D, gd->back_texture);
	... vao/bo, GL_STREAM_DRAW ...
	glVertexAttribPointer(vert_coord_loc, 2, GL_INT, GL_FALSE, sizeof(GLint) * 2, NULL);
	glDrawElements(GL_TRIANGLES, nrects * 6, GL_UNSIGNED_INT, NULL);
	...
}
```
(`gl_common.c:1110-1160`)

Per damage rect, **one quad of 4 vertices × 2 GLint** (no separate texcoord attribute — the
vertex shader reuses `coord` as `texcoord`), y-flipped by `gd->height - y`. Vertex order:
`(x1, H-y2), (x2, H-y2), (x2, H-y1), (x1, H-y1)` = bottom-left, bottom-right, top-right,
top-left in GL coordinates. Indices `0,1,2, 2,3,0`.

It **does not** bind a framebuffer: it relies on `_gl_compose`/`_gl_fill` having restored
`GL_DRAW_FRAMEBUFFER = 0` (and `_gl_compose` also setting `glDrawBuffer(GL_BACK)`,
`gl_common.c:470-471`). It also does **not** touch `glActiveTexture` (unit 2 was restored to 0
by `_gl_compose`, and `GL_TEXTURE0` is active), does not disable blending, and does **not** call
`gl_check_err()`. `vert_in_texcoord_loc` is left disabled, so attribute 1 reads its (unused)
generic value.

`vert_coord_loc = 0`, `vert_in_texcoord_loc = 1` (`gl_common.h:285-286`).

---

## 4. The compose path

### 4.1 `gl_compose` (the `backend_operations::compose` entry point)

```c
// TODO(yshui) make use of reg_visible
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

	// Until we start to use glClipControl, reg_tgt, dst_x and dst_y and
	// in a different coordinate system than the one OpenGL uses.
	// OpenGL window coordinate (or NDC) has the origin at the lower left of the
	// screen, with y axis pointing up; Xorg has the origin at the upper left of the
	// screen, with y axis pointing down. We have to do some coordinate conversion in
	// this function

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

	free(indices);
	free(coord);
}
```
(`gl_common.c:548-589`)

Key facts:
* `reg_visible` is **ignored** (marked `attr_unused`).
* `x_rect_to_coords` is called with `extent_height = texture_height = inner->height` — i.e. the
  drawing extent is assumed to equal the pixmap height. `root_height` is `gd->height` (the back
  buffer height, set by `gl_resize`).
* Target is always `gd->back_fbo`, never the default framebuffer.
* `mask_offset` is computed as `mask_dst - image_dst` and then used for **two unrelated things**:
  the `mask_offset` uniform, and the `lerp` rescale denominator.

### 4.2 `x_rect_to_coords` — the coordinate layout (verbatim)

```c
/// Convert rectangles in X coordinates to OpenGL vertex and texture coordinates
/// @param[in] nrects, rects   rectangles
/// @param[in] image_dst       origin of the OpenGL texture, affect the calculated texture
///                            coordinates
/// @param[in] extend_height   height of the drawing extent
/// @param[in] texture_height  height of the OpenGL texture
/// @param[in] root_height     height of the back buffer
/// @param[in] y_inverted      whether the texture is y inverted
/// @param[out] coord, indices output
void x_rect_to_coords(int nrects, const rect_t *rects, coord_t image_dst,
                      int extent_height, int texture_height, int root_height,
                      bool y_inverted, GLint *coord, GLuint *indices) {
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

		// log_trace("Rect %d: %f, %f, %f, %f -> %d, %d, %d, %d",
		//          ri, rx, ry, rxe, rye, rdx, rdy, rdxe, rdye);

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
}
```
(`gl_common.c:484-546`)

**Layout: 16 `GLint` per rect = 4 vertices × (vx, vy, tx, ty), interleaved.** Index `i*16 + 4k`
is vertex `k`'s `(x, y)`; index `i*16 + 4k + 2` is vertex `k`'s `(tx, ty)`. Vertex order is
BL, BR, TR, TL in GL space. Indices: `4i+0, 4i+1, 4i+2, 4i+2, 4i+3, 4i+0`.

Written out with `H = root_height`, `dx = image_dst.x`, `dy_gl = H - image_dst.y - extent_height`
(the GL-space y of the image's bottom edge), for an X-space clip rect `(x1,y1,x2,y2)`:

```
vy1 = H - y1   (larger, the rect's *bottom* in X = *top* in GL... note the naming is swapped)
vy2 = H - y2
tx1 = x1 - dx                     ty1 = (H - y2) - dy_gl
tx2 = tx1 + (x2 - x1)             ty2 = ty1 + ((H - y1) - (H - y2)) = ty1 + (y2 - y1)
if y_inverted: ty1 = texture_height - ty1 ; ty2 = texture_height - ty2

vertex 0 = (x1,       H - y2)   tex (tx1, ty1)
vertex 1 = (x2,       H - y2)   tex (tx2, ty1)
vertex 2 = (x2,       H - y1)   tex (tx2, ty2)
vertex 3 = (x1,       H - y1)   tex (tx1, ty2)
```

Because `y_inverted` is true for every image in practice, the texture y's end up
`ty1 = texture_height - ((H - y2) - dy_gl)` which, substituting `dy_gl`, is
`y2 - image_dst.y` — i.e. the ordinary top-down X-space offset into the pixmap. So the
composite of the two flips yields: **vertex positions y-flipped into GL space, texture
coordinates left in X space (top-down), in pixels.**

Texture coordinates are **pixel** coordinates, not normalized — the win shader uses
`texelFetch(tex, ivec2(texcoord), 0)`, and the vertex shader passes
`texcoord = in_texcoord + texorig` with `texorig = (0,0)`.

The `image_dst.y` adjustment `H - image_dst.y - extent_height` uses `extent_height`, which
`gl_compose` passes as `inner->height` (the **pixmap** height), not the animated destination
height. See §4.3 for why that matters.

### 4.3 How the window is drawn *scaled* during the zoom/resize animation

There is **no** `IMAGE_OP_RESIZE`, no `IMAGE_OP_RESIZE_TEX`, no `glx_image_op`, and
`enum image_operations` has exactly one member (`backend.h:89-92`). The scaling is done entirely
by **rewriting the texture coordinates** in `gl_compose`'s `lerp` block, driven by the
overloaded `mask_dst` parameter.

**Step 1 — the animation mutates `w->g` in place.** In `draw_callback_impl`'s per-window
animation step (`src/picom.c:611-780`) a spring integrator updates
`w->animation_center_x/y`, `w->animation_w/h` (`picom.c:653-698`) and then:

```c
			w->g.x = (int16_t)new_animation_x;
			w->g.y = (int16_t)new_animation_y;
			w->g.width = (uint16_t)new_animation_w;
			w->g.height = (uint16_t)new_animation_h;
```
(`src/picom.c:731-734`)

**Step 2 — derived geometry follows, but the pixmap does not.** On a size change:

```c
			// Submit window size change
			if (size_changed) {
				win_on_win_size_change(ps, w);

				pixman_region32_clear(&w->bounding_shape);
				pixman_region32_fini(&w->bounding_shape);
				pixman_region32_init_rect(&w->bounding_shape, 0, 0,
				                          (uint)w->widthb, (uint)w->heightb);

				win_clear_flags(w, WIN_FLAGS_PIXMAP_STALE);
				win_process_image_flags(ps, w);
			}
```
(`src/picom.c:748-761`)

`win_on_win_size_change` recomputes `w->widthb = w->g.width + w->g.border_width * 2;` and
`w->heightb = w->g.height + w->g.border_width * 2;` (`src/win.c:1385-1387`). The explicit
`win_clear_flags(w, WIN_FLAGS_PIXMAP_STALE)` **suppresses the re-bind** that
`win_on_win_size_change`'s `win_set_flags(w, WIN_FLAGS_IMAGES_STALE)` (`src/win.c:1399`) would
otherwise trigger. Net effect: `w->widthb/heightb` and `w->bounding_shape` track the *animated*
size while `win_image`'s `gl_texture.width/height` stay at the **real, un-animated pixmap
size**.

**Step 3 — `paint_all_new` passes both sizes to the backend.**

```c
		auto real_win_mode = w->mode;
		coord_t window_coord = {.x = w->g.x, .y = w->g.y};
		coord_t dest_coord = {.x = w->g.x + w->widthb, .y = w->g.y + w->heightb};
```
(`src/backend/backend.c:265-267`)

and the non-animating draw:

```c
		// Draw window on target
		bool is_animating = 0 < w->animation_progress && w->animation_progress < 1.0;
		if (!is_animating) {
			ps->backend_data->ops->compose(ps->backend_data, w->win_image,
			                               window_coord, NULL, dest_coord,
			                               &reg_paint_in_bound, &reg_visible, true);
		} else {
```
(`src/backend/backend.c:413-419`)

so `image_dst = (g.x, g.y)` and `mask_dst = (g.x + widthb, g.y + heightb)`; `mask` is `NULL`.

**Step 4 — `gl_compose` turns that into a scale.**
`mask_offset = mask_dst - image_dst = (widthb, heightb)` = the **destination size**, and:

```c
	if (lerp) {
		for (unsigned int i = 2; i < 16; i+=4) {
			coord[i+0] = lerp_range(0, mask_offset.x, 0, inner->width, coord[i+0]);
			coord[i+1] = lerp_range(0, mask_offset.y, 0, inner->height, coord[i+1]);
		}
	}
```
(`gl_common.c:578-583`)

```c
static inline int attr_const lerp_range(int a, int b, int c, int d, int value) {
	ASSERT_IN_RANGE(value, a, b);
	return (d-c)*(value-a)/(b-a) + c;
}
```
(`src/utils.h:144-148`)

so each texture coordinate becomes `tx * inner->width / widthb` and
`ty * inner->height / heightb` — mapping the destination rectangle
`[0, widthb] × [0, heightb]` onto the pixmap `[0, inner->width] × [0, inner->height]`. With
`GL_NEAREST` filtering (§2.1) this is a **nearest-neighbour scale**, and with integer
truncation in `lerp_range`.

**Two behaviours that must be reproduced bit-for-bit (or deliberately fixed):**

1. **Only the first rect is rescaled.** The loop condition is `i < 16`, not
   `i < nrects * 16`, so `coord[2,3]`, `coord[6,7]`, `coord[10,11]`, `coord[14,15]` — the four
   texcoord pairs of rect **0** only — are remapped. Every further damage rect of the same
   compose call keeps unscaled texture coordinates. `reg_paint_in_bound` is frequently a single
   rect (undamaged, unshaped windows), which is why this mostly goes unnoticed.
2. **`extent_height` is the pixmap height, not the destination height.** `gl_compose` passes
   `inner->height` for both `extent_height` and `texture_height` (`gl_common.c:575-576`), so the
   y origin used for texture coordinates is derived from the pixmap height while the vertex
   rect comes from the animated bounding shape; combined with the `lerp` rescale the vertical
   mapping is `(y - g.y) * inner->height / heightb` only when `heightb == inner->height`
   cancels out the origin term — i.e. the vertical scale is applied on top of an origin that
   assumed no scaling.

`ASSERT_IN_RANGE` is a debug assert; with `widthb == 0` or `heightb == 0` (which the animation
code can produce — `src/picom.c:744-753` sets `w->g.width = 0; w->g.height = 0;` for zoom-out
tag animations) `lerp_range` divides by zero. Guard this in the port.

**`lerp` is `true` for:** the root/wallpaper compose (`backend.c:226-228`), the plain window
compose (`backend.c:416-418`), and `process_window_for_painting`'s compose
(`backend.c:95-97`). It is **`false`** only for the shadow compose (`backend.c:360-362`), where
`mask_dst` really is the mask origin (`window_coord`).

### 4.4 The animating branch of `paint_all_new` (verbatim)

```c
		// Draw window on target
		bool is_animating = 0 < w->animation_progress && w->animation_progress < 1.0;
		if (!is_animating) {
			ps->backend_data->ops->compose(ps->backend_data, w->win_image,
			                               window_coord, NULL, dest_coord,
			                               &reg_paint_in_bound, &reg_visible, true);
		} else {
			if (is_animating && w->old_win_image) {
				bool is_focused = win_is_focused_raw(ps, w);
				if (!is_focused && w->focused && w->opacity_is_set)
					is_focused = true;
				assert(w->old_win_image);

				bool resizing =
					w->g.width != w->pending_g.width ||
					w->g.height != w->pending_g.height;

				// Only animate opacity here if we are resizing
				// a transparent window
				process_window_for_painting(ps, w, w->win_image,
								is_focused ? 1.0 : w->opacity >= 1 ? 1.0 : w->animation_progress,
								&reg_bound, &reg_visible,
								&reg_paint, &reg_paint_in_bound);

				// Only do this if size changes as otherwise moving
				// transparent windows will flicker and if you just
				// move so slightly they will keep flickering
				if (resizing && (!is_focused || !w->opacity_is_set)) {
					process_window_for_painting(ps, w, w->old_win_image,
									1.0 - w->animation_progress,
									&reg_bound, &reg_visible,
									&reg_paint, &reg_paint_in_bound);
				}
			} else {
				process_window_for_painting(
				    ps, w, w->win_image, 1.0, &reg_bound, &reg_visible,
				    &reg_paint, &reg_paint_in_bound);
			}
		}
```
(`src/backend/backend.c:413-451`)

`process_window_for_painting` (`src/backend/backend.c:51-101`) — verbatim:

```c
static void process_window_for_painting(session_t *ps, struct managed_win *w,
                                        void *win_image, double additional_alpha,
                                        region_t *reg_bound, region_t *reg_visible,
                                        region_t *reg_paint, region_t *reg_paint_in_bound) {
	coord_t window_coord = {.x = w->g.x, .y = w->g.y};
	coord_t dest_coord = {.x = w->g.x + w->widthb, .y = w->g.y + w->heightb};

	region_t reg_visible_local;
	region_t reg_bound_local;
	{
		// The bounding shape, in window local coordinates
		pixman_region32_init(&reg_bound_local);
		pixman_region32_copy(&reg_bound_local, reg_bound);
		pixman_region32_translate(&reg_bound_local, -w->g.x, -w->g.y);

		pixman_region32_init(&reg_visible_local);
		pixman_region32_intersect(&reg_visible_local, reg_visible, reg_paint);
		pixman_region32_translate(&reg_visible_local, -w->g.x, -w->g.y);
		pixman_region32_intersect(&reg_visible_local, &reg_visible_local,
		                          &reg_bound_local);
	}

	auto new_img = ps->backend_data->ops->clone_image(ps->backend_data, win_image,
	                                                  &reg_visible_local);
	auto reg_frame = win_get_region_frame_local_by_val(w);
	double alpha = additional_alpha * w->opacity;
	ps->backend_data->ops->set_image_property(
	    ps->backend_data, IMAGE_PROPERTY_OPACITY, new_img, &alpha);
	ps->backend_data->ops->image_op(ps->backend_data, IMAGE_OP_APPLY_ALPHA, new_img,
	                                &reg_frame, &reg_visible_local,
	                                (double[]){1.0});
	pixman_region32_fini(&reg_frame);
	ps->backend_data->ops->compose(ps->backend_data, new_img,
			       window_coord, NULL, dest_coord,
			       reg_paint_in_bound, reg_visible, true);
	ps->backend_data->ops->release_image(ps->backend_data, new_img);
	pixman_region32_fini(&reg_visible_local);
	pixman_region32_fini(&reg_bound_local);
}
```

So during an animation the window is composed through a **clone** whose `opacity` is
`additional_alpha * w->opacity`, after an `IMAGE_OP_APPLY_ALPHA` with factor `1.0` over the
frame region. Because `gl_image_op` → `gl_image_decouple` (refcount > 1 after the clone) this
**copies the texture into a fresh `GL_RGBA8` texture every frame, for every animating window**
(§5.4). The `1.0` alpha makes the operation a no-op numerically, but the decouple still happens
— that is what makes `win_image` scalable-without-clobbering and what the port must replicate
(or optimize away, knowing the visual result is identical).

`w->old_win_image` is a `clone_image` of `win_image` snapshotted when a geometry animation
starts (`src/win.c:728-741`), guarded by `w->reg_ignore_valid`, and released on the next
snapshot / on `win_release_pixmap` (`src/win.c:310-315`, `2532-2535`).

### 4.5 `_gl_compose` — the actual draw (full description)

`gl_common.c:351-482`. Order of operations:

1. Resolve `inner = (struct gl_texture *)img->inner` and
   `mask_texture = mask ? ((struct gl_texture *)mask->inner)->texture : gd->default_mask_texture`
   (`:357-360`). Bail with `log_error("Missing texture.")` if `!img || !inner->texture`
   (`:361-364`) — note the `!img` check happens *after* dereferencing `img`.
2. `brightness = 0`, or `gl_average_texture_color(base, img)` if `img->max_brightness < 1.0`
   (`:366-369`).
3. `win_shader = inner->shader ?: gd->default_shader` (`:371-374`); `glUseProgram(prog)`.
   `inner->shader` is set only through `IMAGE_PROPERTY_CUSTOM_SHADER`
   (`gl_set_image_property`, `gl_common.c:1176-1186`), and `paint_all_new` explicitly sets it to
   `NULL` for every window every frame (`backend.c:402-404`) → always `default_shader` here.
4. Upload all uniforms (table in §3.4), `:378-424`.
5. Bind textures: unit 2 ← `mask_texture`, unit 1 ← `brightness`, unit 0 ← `inner->texture`,
   leaving `GL_TEXTURE0` active (`:426-436`).
6. `glGenVertexArrays(1,&vao)` + bind; `glGenBuffers(2, bo)`; `bo[0]` → `GL_ARRAY_BUFFER`,
   `bo[1]` → `GL_ELEMENT_ARRAY_BUFFER`; `glBufferData(..., sizeof(GLint)*nrects*16, coord, GL_STATIC_DRAW)`
   and `glBufferData(..., sizeof(GLuint)*nrects*6, indices, GL_STATIC_DRAW)` (`:438-448`).
7. Attribute setup — **both attributes are `GL_INT`, unnormalized, stride 4 ints:**
   ```c
	glEnableVertexAttribArray(vert_coord_loc);
	glEnableVertexAttribArray(vert_in_texcoord_loc);
	glVertexAttribPointer(vert_coord_loc, 2, GL_INT, GL_FALSE, sizeof(GLint) * 4, NULL);
	glVertexAttribPointer(vert_in_texcoord_loc, 2, GL_INT, GL_FALSE,
	                      sizeof(GLint) * 4, (void *)(sizeof(GLint) * 2));
   ```
   (`:450-454`). `glVertexAttribPointer` with `GL_INT` converts to float in the shader
   (`in vec2`), which is what `vertex_shader` declares. A Rust port using
   `vertex_attrib_pointer_i32`/`glVertexAttribIPointer` would be **wrong** here.
8. `glBindFramebuffer(GL_DRAW_FRAMEBUFFER, target)` then
   `glDrawElements(GL_TRIANGLES, nrects * 6, GL_UNSIGNED_INT, NULL)` (`:455-456`).
9. Teardown — disable both attrib arrays, unbind+delete VAO, unbind texture units 2/1/0
   (leaving unit 0 active), `glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0)`,
   `glDrawBuffer(GL_BACK)`, unbind+delete both BOs, `glUseProgram(0)`, `gl_check_err()`
   (`:458-481`).

Blending stays at `(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)`, so windows are composited bottom-to-top
with premultiplied "over" straight into `back_fbo`.

`_gl_compose` is also reused by `gl_shadow_from_mask` with a hand-built single-rect coord array
(`gl_common.c:1264-1274`).

---

## 5. Image structs and `image_op`

### 5.1 `struct backend_image` (the handle handed to the core)

```c
struct backend_image_inner_base {
	int refcount;
	bool has_alpha;
};

struct backend_image {
	// Backend dependent inner image data
	struct backend_image_inner_base *inner;
	double opacity;
	double dim;
	double max_brightness;
	double corner_radius;
	// Effective size of the image
	int ewidth, eheight;
	bool color_inverted;
	int border_width;
};
```
(`src/backend/backend_common.h:29-45`)

Constructed by:

```c
struct backend_image *default_new_backend_image(int w, int h) {
	auto ret = ccalloc(1, struct backend_image);
	ret->opacity = 1;
	ret->dim = 0;
	ret->max_brightness = 1;
	ret->eheight = h;
	ret->ewidth = w;
	ret->color_inverted = false;
	ret->corner_radius = 0;
	return ret;
}
```
(`src/backend/backend_common.c:494-504`; declared `backend_common.h:87`)
— note `border_width` is left at 0 by `ccalloc`.

### 5.2 `ewidth`/`eheight` vs `width`/`height`

* `gl_texture.width/height` (`gl_common.h:85`) = the **real** texture/pixmap size, from
  `xcb_get_geometry` at bind time (`glx.c:398-399`). This is what the GL code uses:
  `x_rect_to_coords`'s `texture_height`, the `lerp` denominator's numerator,
  `gl_average_texture_color`'s `texsize`, `gl_resize`'s `glTexImage2D`.
* `backend_image.ewidth/eheight` = the **effective** (advertised) size, set by
  `IMAGE_PROPERTY_EFFECTIVE_SIZE`. In this backend it is **written but never read** — grep
  shows the only consumer comment is in `default_set_image_property`:
  ```c
	case IMAGE_PROPERTY_EFFECTIVE_SIZE:
		// texture is already set to repeat, so nothing else we need to do
		tex->ewidth = iargs[0];
		tex->eheight = iargs[1];
		break;
  ```
  (`backend_common.c:471-476`, in `default_set_image_property`). The intended semantics ("the image will
  be tiled to fit", `backend.h:71-73`) are realized purely by `GL_REPEAT` wrap mode (§2.1) — the
  root image is the only user (`src/picom.c:1015-1017`), and in this fork the `lerp` path
  overrides it anyway (§7).
* Note the shaders use `textureSize(tex, 0)` (the **real** size) for the corner-radius SDF:
  `win_shader_glsl`'s `vec2 outer_size = vec2(textureSize(tex, 0));`. So **rounded corners are
  computed in pixmap space, not destination space** — during a zoom animation the corner radius
  is scaled along with the content.

### 5.3 `default_set_image_property` / `gl_set_image_property`

```c
bool gl_set_image_property(backend_t *backend_data, enum image_properties prop,
                           void *image_data, void *args) {
	if (prop != IMAGE_PROPERTY_CUSTOM_SHADER) {
		return default_set_image_property(backend_data, prop, image_data, args);
	}

	struct backend_image *img = image_data;
	auto inner = (struct gl_texture *)img->inner;
	inner->shader = args;
	return true;
}
```
(`gl_common.c:1176-1186`)

`default_set_image_property` (`backend_common.c:465-487`, quoted in §5.2) is a plain field write for
`INVERTED` (`bool*`), `DIM_LEVEL` (`double*`), `OPACITY` (`double*`), `EFFECTIVE_SIZE`
(`int[2]`), `CORNER_RADIUS` (`double*`), `MAX_BRIGHTNESS` (`double*`), `BORDER_WIDTH`
(`int*`); `CUSTOM_SHADER` is a no-op there.

Documented application order (`backend.h:56-59`):
> Corner radius -> Color inversion -> Dimming -> Opacity multiply -> Limit maximum brightness

(The actual GLSL order in `default_post_processing` is invert → dim → opacity → brightness clamp
→ corner/border, i.e. corner radius is applied **last**, not first.)

Note `IMAGE_PROPERTY_CUSTOM_SHADER` stores the pointer on the **shared** `inner`, not on the
per-handle `backend_image`, so it survives `clone_image`.

### 5.4 `gl_image_op` and its two helpers

```c
bool gl_image_op(backend_t *base, enum image_operations op, void *image_data,
                 const region_t *reg_op, const region_t *reg_visible attr_unused, void *arg) {
	struct backend_image *tex = image_data;
	switch (op) {
	case IMAGE_OP_APPLY_ALPHA:
		gl_image_decouple(base, tex);
		assert(tex->inner->refcount == 1);
		gl_image_apply_alpha(base, tex, reg_op, *(double *)arg);
		break;
	}

	return true;
}
```
(`gl_common.c:1162-1174`)

**`IMAGE_OP_APPLY_ALPHA` is the only operation.** There is no `IMAGE_OP_RESIZE`,
`IMAGE_OP_RESIZE_TEX`, or `glx_image_op` anywhere in the tree (`enum image_operations`,
`backend.h:89-92`).

`gl_image_apply_alpha` — multiply the alpha channel in `reg_op` by `alpha`, in place:

```c
static void gl_image_apply_alpha(backend_t *base, struct backend_image *img,
                                 const region_t *reg_op, double alpha) {
	// Result color = 0 (GL_ZERO) + alpha (GL_CONSTANT_ALPHA) * original color
	auto inner = (struct gl_texture *)img->inner;
	glBlendFunc(GL_ZERO, GL_CONSTANT_ALPHA);
	glBlendColor(0, 0, 0, (GLclampf)alpha);
	GLuint fbo;
	glGenFramebuffers(1, &fbo);
	glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fbo);
	glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
	                       inner->texture, 0);
	glDrawBuffer(GL_COLOR_ATTACHMENT0);
	_gl_fill(base, (struct color){0, 0, 0, 0}, reg_op, fbo, inner->height,
	         !inner->y_inverted);
	glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
	glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fbo);
}
```
(`gl_common.c:1091-1108`)

Trick: `dst = 0*src + alpha*dst`, driven by a transparent-black fill over `reg_op`. Note
`y_inverted` is **negated** (`!inner->y_inverted`) because the region is in image-local
top-down coordinates while the FBO is bottom-up. `fbo` is created and destroyed per call.

`gl_image_decouple` — copy-on-write of a shared texture (`gl_common.c:993-1089`):

```c
/// Actually duplicate a texture into a new one, if this texture is shared
static inline void gl_image_decouple(backend_t *base, struct backend_image *img) {
	if (img->inner->refcount == 1) {
		return;
	}
	auto gd = (struct gl_data *)base;
	auto inner = (struct gl_texture *)img->inner;
	auto new_tex = ccalloc(1, struct gl_texture);

	new_tex->texture = gl_new_texture(GL_TEXTURE_2D);
	new_tex->y_inverted = true;
	new_tex->height = inner->height;
	new_tex->width = inner->width;
	new_tex->refcount = 1;
	new_tex->user_data = gd->decouple_texture_user_data(base, inner->user_data);

	glBindTexture(GL_TEXTURE_2D, new_tex->texture);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, new_tex->width, new_tex->height, 0,
	             GL_BGRA, GL_UNSIGNED_BYTE, NULL);
	glBindTexture(GL_TEXTURE_2D, 0);

	assert(gd->present_prog);
	glUseProgram(gd->present_prog);
	glBindTexture(GL_TEXTURE_2D, inner->texture);
	... fbo → new_tex->texture, glDrawBuffer(GL_COLOR_ATTACHMENT0), glClearColor(0,0,0,0), glClear ...
```
then a single full-size quad (verbatim):
```c
	GLint coord[] = {
		// top left
		0, 0,                 // vertex coord
		0, 0,                 // texture coord

		// top right
		new_tex->width, 0, // vertex coord
		new_tex->width, 0, // texture coord

		// bottom right
		new_tex->width, new_tex->height,
		new_tex->width, new_tex->height,

		// bottom left
		0, new_tex->height,
		0, new_tex->height,
	};
	GLuint indices[] = {0, 1, 2, 2, 3, 0};
```
drawn with `vert_coord_loc`/`vert_in_texcoord_loc` (`GL_INT`, stride 4 ints) and
`glDrawElements(GL_TRIANGLES, 6, ...)`, then:
```c
	img->inner = (struct backend_image_inner_base *)new_tex;
	inner->refcount--;
```
(`gl_common.c:1029-1089`)

Important details: the copy is always **`GL_RGBA8` / `GL_BGRA`**, filtered `GL_NEAREST` with
`GL_REPEAT` (from `gl_new_texture`), `y_inverted` forced to `true`, and the blit uses
`present_prog` (`present_vertex_shader` + `dummy_frag`, i.e. `texelFetch`) — so it is an exact
texel copy with no flip. `new_tex->has_alpha` is left **false** by `ccalloc`, and
`new_tex->shader` is **not** copied. The new `user_data` is an empty `_glx_pixmap`
(`glx_decouple_user_data`, §2.2), so releasing the clone destroys only the texture.

`default_clone_image` — the cheap, shared clone:

```c
void *default_clone_image(backend_t *base attr_unused, const void *image_data,
                          const region_t *reg_visible attr_unused) {
	auto new_img = ccalloc(1, struct backend_image);
	*new_img = *(struct backend_image *)image_data;
	new_img->inner->refcount++;
	return new_img;
}
```
(`backend_common.c:457-463`, declared `backend_common.h:83`)

`glx_ops.clone_image = default_clone_image` — the `gl_clone` prototype in `gl_common.h:163` has
**no definition** in the tree.

`default_is_image_transparent` (`backend_common.c:489-492`):
```c
bool default_is_image_transparent(backend_t *base attr_unused, void *image_data) {
	struct backend_image *img = image_data;
	return img->opacity < 1 || img->inner->has_alpha;
}
```

### 5.5 `gl_make_mask` (used because `corner-radius != 0`)

```c
void *gl_make_mask(backend_t *base, geometry_t size, const region_t *reg) {
	auto tex = ccalloc(1, struct gl_texture);
	auto img = default_new_backend_image(size.width, size.height);
	tex->width = size.width;
	tex->height = size.height;
	tex->texture = gl_new_texture(GL_TEXTURE_2D);
	tex->has_alpha = false;
	tex->y_inverted = true;
	img->inner = (struct backend_image_inner_base *)tex;
	img->inner->refcount = 1;

	glBindTexture(GL_TEXTURE_2D, tex->texture);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_BORDER);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_BORDER);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RED, size.width, size.height, 0, GL_RED,
	             GL_UNSIGNED_BYTE, NULL);
	glBindTexture(GL_TEXTURE_2D, 0);

	GLuint fbo;
	glBlendFunc(GL_ONE, GL_ZERO);
	glGenFramebuffers(1, &fbo);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo);
	glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
	                       tex->texture, 0);
	glDrawBuffer(GL_COLOR_ATTACHMENT0);
	glClearColor(0, 0, 0, 1);
	glClear(GL_COLOR_BUFFER_BIT);
	_gl_fill(base, (struct color){1, 1, 1, 1}, reg, fbo, size.height, false);
	glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
	glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fbo);
	return img;
}
```
(`gl_common.c:714-746`)

`GL_RED` single-channel, `GL_CLAMP_TO_BORDER`, `y_inverted = false` passed to `_gl_fill` (the
region is already in the same orientation as the mask texture).

`win_bind_mask` (`src/win.c:359-373`) creates it at `w->widthb × w->heightb` from
`win_get_bounding_shape_global_by_val` translated to local coords, then sets
`IMAGE_PROPERTY_CORNER_RADIUS` to `w->corner_radius`. **With `corner-radius = 16` every window
gets a mask image** (`backend.c:251-253`), even though in the plain window compose path
`compose(..., mask = NULL, ...)` (`backend.c:416-418`) — so the mask is created but only
actually used for the shadow path (`backend.c:353-358`), which is disabled here. It is also
what makes `win_is_solid`/`w->mode` computations behave.

---

## 6. `paint_all_new` — numbered walk-through

`src/backend/backend.c:129-484`. Called once per frame from `draw_callback_impl`:
`paint_all_new(ps, bottom, false);` (`src/picom.c:1502`) with `ignore_damage = false`; `t` =
`bottom`, the lowest window in the `prev_trans` chain built by `paint_preprocess`.

1. **Device reset check** (`:130-133`):
   ```c
	if (ps->backend_data->ops->device_status &&
	    ps->backend_data->ops->device_status(ps->backend_data) != DEVICE_STATUS_NORMAL) {
		return handle_device_reset(ps);
	}
   ```
   `gl_device_status` returns `DEVICE_STATUS_NORMAL` unless `GL_ARB_robustness` is present and
   `glGetGraphicsResetStatusARB() != GL_NO_ERROR` (`gl_common.c:1365-1374`).
   `handle_device_reset` `sleep(5)` then `ev_break(ps->loop, EVBREAK_ALL)` (`:103-126`).

2. **Optional XSync fence** (`:134-143`) — only if `ps->o.xrender_sync_fence`; disables itself
   permanently on failure.

3. **Damage region** (`:144-158`):
   ```c
	region_t reg_damage;
	if (!ignore_damage) {
		reg_damage = get_damage(ps, !ps->o.use_damage);
	} else {
		pixman_region32_init(&reg_damage);
		pixman_region32_copy(&reg_damage, &ps->screen_reg);
	}

	if (!pixman_region32_not_empty(&reg_damage)) {
		pixman_region32_fini(&reg_damage);
		return;
	}
   ```
   `get_damage` (`:27-49`) — verbatim:
   ```c
	region_t get_damage(session_t *ps, bool all_damage) {
		region_t region;
		auto buffer_age_fn = ps->backend_data->ops->buffer_age;
		int buffer_age = buffer_age_fn ? buffer_age_fn(ps->backend_data) : -1;

		if (all_damage) {
			buffer_age = -1;
		}

		pixman_region32_init(&region);
		if (buffer_age == -1 || buffer_age > ps->ndamage) {
			pixman_region32_copy(&region, &ps->screen_reg);
		} else {
			for (int i = 0; i < buffer_age; i++) {
				auto curr = ((ps->damage - ps->damage_ring) + i) % ps->ndamage;
				log_trace("damage index: %d, damage ring offset: %td", i, curr);
				dump_region(&ps->damage_ring[curr]);
				pixman_region32_union(&region, &region, &ps->damage_ring[curr]);
			}
			pixman_region32_intersect(&region, &region, &ps->screen_reg);
		}
		return region;
	}
   ```
   With `use_damage = true`: `buffer_age` comes from `GLX_BACK_BUFFER_AGE_EXT` (§1.8). A
   `buffer_age` of `-1` (extension absent, or age 0) or `> ps->ndamage` forces a full-screen
   repaint. Otherwise the union of the `buffer_age` most recent ring entries starting at
   `ps->damage`, clipped to `ps->screen_reg`. Ring size `ps->ndamage = max_buffer_age = 5`,
   allocated in `redirect_start` (`src/picom.c:1270-1279`), head at
   `ps->damage_ring + ps->ndamage - 1`.

4. **`reg_paint`** (`:173-208`). With `blur_method == BLUR_METHOD_NONE` the whole blur-expansion
   branch is skipped and `reg_paint` is just a copy of `reg_damage`:
   ```c
	region_t reg_paint;
	assert(ps->o.blur_method != BLUR_METHOD_INVALID);
	if (ps->o.blur_method != BLUR_METHOD_NONE && ps->backend_data->ops->get_blur_size) {
		... resize_region_in_place(&reg_damage, ...); reg_paint = resize_region(...) ...
	} else {
		pixman_region32_init(&reg_paint);
		pixman_region32_copy(&reg_paint, &reg_damage);
	}
   ```
   (The blur branch inflates both `reg_damage` and `reg_paint` by
   `blur_{width,height} * t->stacking_rank` — irrelevant here, and `reg_damage` is *mutated*
   there, which is why `present` later gets the inflated region. With blur off, `reg_damage`
   stays exactly the buffer-age union.)

5. **`reg_visible`** (`:210-219`):
   ```c
	region_t reg_visible;
	pixman_region32_init(&reg_visible);
	pixman_region32_copy(&reg_visible, &ps->screen_reg);
	if (t) {
		pixman_region32_subtract(&reg_visible, &reg_visible, t->reg_ignore);
	}
   ```
   `reg_ignore` is the region obscured by everything above a window
   (`src/win.h:172-177`) — the classic occlusion optimization. The GL backend ignores
   `reg_visible` entirely (`gl_compose`'s `attr_unused`), so this only affects the legacy
   backend and the `reg_visible_local` hints.

6. **`prepare` hook** (`:221-223`) — `glx_ops.prepare == NULL`, no-op.

7. **Background fill** (`:225-232`):
   ```c
	if (ps->root_image) {
		ps->backend_data->ops->compose(ps->backend_data, ps->root_image,
		                               (coord_t){0}, NULL, (coord_t){.x = ps->root_width, .y = ps->root_height},
		                               &reg_paint, &reg_visible, true);
	} else {
		ps->backend_data->ops->fill(ps->backend_data, (struct color){0, 0, 0, 1},
		                            &reg_paint);
	}
   ```
   See §7. Note `lerp = true` and `mask_dst = (root_width, root_height)`.

8. **Per-window loop, bottom → top** — `for (auto w = t; w; w = w->prev_trans)` (`:239`):

   8a. `pixman_region32_subtract(&reg_visible, &ps->screen_reg, w->reg_ignore);` (`:240`) —
       `reg_visible` is *recomputed from scratch* for each window (not narrowed cumulatively).
       Three asserts follow: no `WIN_FLAGS_IMAGE_ERROR`, no `WIN_FLAGS_PIXMAP_STALE`, no
       `WIN_FLAGS_PIXMAP_NONE` (`:241-243`).

   8b. **Bounding shapes** (`:245-249`):
   ```c
		auto reg_bound = win_get_bounding_shape_global_by_val(w);
		auto reg_bound_no_corner =
		    win_get_bounding_shape_global_without_corners_by_val(w);
   ```
   `win_get_bounding_shape_global_by_val` (`src/win.h:506-512`) copies `w->bounding_shape` and
   translates by `(w->g.x, w->g.y)`. During an animation `w->bounding_shape` was re-inited to
   `rect(0, 0, w->widthb, w->heightb)` (`src/picom.c:752-757`) — the **animated** size.
   `win_region_remove_corners` subtracts the four `corner_radius`-sized corner squares
   (`src/win.h:494-499`).

   8c. **Mask binding** (`:251-253`):
   ```c
		if (!w->mask_image && (w->bounding_shaped || w->corner_radius != 0)) {
			win_bind_mask(ps->backend_data, w);
		}
   ```
   With `corner-radius = 16` this triggers for every window (§5.5).

   8d. **Clip region** (`:255-259`):
   ```c
		region_t reg_paint_in_bound;
		pixman_region32_init(&reg_paint_in_bound);
		pixman_region32_intersect(&reg_paint_in_bound, &reg_bound, &reg_paint);
   ```

   8e. **Coordinates** (`:265-267`) — `window_coord = (g.x, g.y)`,
       `dest_coord = (g.x + widthb, g.y + heightb)`.

   8f. **Blur — SKIPPED.** The whole block `:269-331` is gated on `w->blur_background`, which
       requires `ps->o.blur_method != BLUR_METHOD_NONE` (set in `win_determine_blur_background`).
       With blur off, `w->blur_background == false` for every window. A Rust port with blur
       disabled can drop `gl_blur`, `gl_create_blur_context`, `gl_get_blur_size` and
       `src/backend/gl/blur.c` entirely; `paint_all_new` then needs no `get_blur_size` call
       (step 4) and `ps->backend_blur_context` can be NULL.

   8g. **Shadow — SKIPPED.** `:334-369` is gated on `w->shadow`, which is false with
       `shadow = false`. When it *does* run it sets `IMAGE_PROPERTY_OPACITY` on
       `w->shadow_image`, computes `shadow_coord = (g.x + shadow_dx, g.y + shadow_dy)`,
       optionally subtracts `reg_bound_no_corner` and passes `w->mask_image` with
       `IMAGE_PROPERTY_INVERTED = true` as the mask, then `compose(..., lerp = false)` — the
       **only** `lerp == false` call site. With shadows off, `gl_shadow_from_mask`,
       `gl_create_shadow_context`, `backend_render_shadow_from_mask` and `shadow_shader` are all
       dead.

   8h. **Image properties on `w->win_image`** (`:371-405`) — verbatim:
   ```c
		{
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
				    ps->backend_data, IMAGE_PROPERTY_BORDER_WIDTH,
				    w->win_image, &border_width);
				if (w->old_win_image) {
					// TODO(dccsillag): explain why the following is
					// "necessary"
					double zero = 0.0;
					ps->backend_data->ops->set_image_property(
					    ps->backend_data, IMAGE_PROPERTY_BORDER_WIDTH,
					    w->old_win_image, &zero);
					ps->backend_data->ops->set_image_property(
					    ps->backend_data, IMAGE_PROPERTY_CORNER_RADIUS,
					    w->old_win_image, &zero);
				}
			}

			ps->backend_data->ops->set_image_property(
			    ps->backend_data, IMAGE_PROPERTY_CUSTOM_SHADER, w->win_image,
			    NULL);
		}
   ```
   Note: `IMAGE_PROPERTY_BORDER_WIDTH` takes an `int*`; the fallback when `g.border_width == 0`
   is `min3(frame_extents.left, .right, .bottom)`. With `corner_radius = 16` the `if` body
   always runs, and the previous-frame snapshot gets radius 0 / border 0. `DIM_LEVEL`,
   `MAX_BRIGHTNESS`, `INVERTED` are **never set here** — they retain
   `default_new_backend_image`'s `0 / 1 / false`, so `dim = 0`, `max_brightness = 1`,
   `invert_color = false` in the shader (this is why the `brightness` sampler path is dead,
   §3.4).

   8i. **Fully-transparent skip** (`:407-411`):
   ```c
		if (w->opacity * MAX_ALPHA < 1) {
			goto skip;
		}
   ```

   8j. **Compose** — §4.3/§4.4.

   8k. `skip:` — `pixman_region32_fini` on `reg_bound`, `reg_bound_no_corner`,
       `reg_paint_in_bound` (`:452-455`).

   Note `reg_visible` is **never** `fini`'d (leak in the original).

9. **Advance the damage ring** (`:459-464`):
   ```c
	ps->damage = ps->damage - 1;
	if (ps->damage < ps->damage_ring) {
		ps->damage = ps->damage_ring + ps->ndamage - 1;
	}
	pixman_region32_clear(ps->damage);
   ```
   The head moves *backwards* and the new head is cleared, ready to accumulate this frame's
   incoming damage. Note this happens **after** the loop and **before** `present`.

10. **Present** (`:466-470`):
    ```c
	if (ps->backend_data->ops->present) {
		// Present the rendered scene
		// Vsync is done here
		ps->backend_data->ops->present(ps->backend_data, &reg_damage);
	}
    ```
    → `glx_present` (§1.7): `gl_present(reg_damage)` blits those rects from `back_texture` to
    the default framebuffer, then `glXSwapBuffers`, then `glFinish()` on non-NVIDIA.

11. `pixman_region32_fini(&reg_damage)` (`:472`). `reg_paint` was `fini`'d at `:457`.

**The `<damage-note>` invariant** (`:164-171`, quoted) is load-bearing for the port:
> If use_damage is enabled, we MUST make sure only the damaged regions of the screen are ever
> touched by the compositor. The reason is that at the beginning of each render, we clear the
> damaged regions with the wallpaper, and nothing else. If later during the render we changed
> anything outside the damaged region, that won't be cleared by the next render, and will thus
> accumulate.

`back_fbo` is **persistent across frames and never cleared** — only the rects in `reg_paint` are
overwritten (by the root compose / `fill`) and then drawn over. `gl_init`'s single
`glClear(GL_COLOR_BUFFER_BIT | GL_STENCIL_BUFFER_BIT)` (`gl_common.c:836`) happens with the
default framebuffer bound, i.e. it does not even clear `back_fbo`; the first frame after
`redirect_start` is a full-screen repaint because `root_damaged` → `force_repaint`
(`src/picom.c:1291-1294`) and `buffer_age` is initially `-1`.

---

## 7. Root background

### 7.1 The atoms and the pixmap

```c
static const char *background_props_str[] = {
    "_XROOTPMAP_ID",
    "_XSETROOT_ID",
    0,
};

xcb_pixmap_t
x_get_root_back_pixmap(xcb_connection_t *c, xcb_window_t root, struct atom *atoms) {
	xcb_pixmap_t pixmap = XCB_NONE;

	// Get the values of background attributes
	for (int p = 0; background_props_str[p]; p++) {
		xcb_atom_t prop_atom = get_atom(atoms, background_props_str[p]);
		winprop_t prop = x_get_prop(c, root, prop_atom, 1, XCB_ATOM_PIXMAP, 32);
		if (prop.nitems) {
			pixmap = (xcb_pixmap_t)*prop.p32;
			free_winprop(&prop);
			break;
		}
		free_winprop(&prop);
	}

	return pixmap;
}
```
(`src/x.c:633-656`)

**Only two atoms in this fork: `_XROOTPMAP_ID` then `_XSETROOT_ID`. `ESETROOT_PMAP_ID` is
*not* checked** (upstream picom does check it; grep confirms the string does not appear anywhere
in this tree). Each is read as a single 32-bit `XCB_ATOM_PIXMAP` property on the root window;
the first one present wins.

`x_is_root_back_pixmap_atom` (`src/x.c:658-666`) checks the same list, and drives
`root_damaged()` on `PropertyNotify`.

### 7.2 `ps->root_image` (new backend)

```c
void root_damaged(session_t *ps) {
	if (ps->root_tile_paint.pixmap) {
		free_root_tile(ps);
	}

	if (!ps->redirected) {
		return;
	}

	if (ps->backend_data) {
		if (ps->root_image) {
			ps->backend_data->ops->release_image(ps->backend_data, ps->root_image);
			ps->root_image = NULL;
		}
		auto pixmap = x_get_root_back_pixmap(ps->c, ps->root, ps->atoms);
		if (pixmap != XCB_NONE) {
			ps->root_image = ps->backend_data->ops->bind_pixmap(
			    ps->backend_data, pixmap, x_get_visual_info(ps->c, ps->vis), false);
			if (ps->root_image) {
				ps->backend_data->ops->set_image_property(
				    ps->backend_data, IMAGE_PROPERTY_EFFECTIVE_SIZE,
				    ps->root_image, (int[]){ps->root_width, ps->root_height});
			} else {
				log_error("Failed to bind root back pixmap");
			}
		}
	}

	// Mark screen damaged
	force_repaint(ps);
}
```
(`src/picom.c:996-1025`)

* Bound with `owned = false` (the pixmap belongs to the wallpaper setter, so it is never freed).
* Visual is the **root** visual `ps->vis`, not the pixmap's own — so depth 24 / no alpha in
  practice → `GLX_TEXTURE_FORMAT_RGB_EXT`.
* `IMAGE_PROPERTY_EFFECTIVE_SIZE` is set to the full screen size, which in the *upstream*
  design makes a small wallpaper tile via `GL_REPEAT`.
* Called from `redirect_start` (`src/picom.c:1291`, followed by `force_repaint` at `:1294`), from
  the root `PropertyNotify` handler when `x_is_root_back_pixmap_atom(ps->atoms, ev->atom)`
  (`src/event.c:461` → `src/x.c:658-666`), and after a backend re-init (`src/picom.c:562`).
* Released in the backend teardown path at `src/picom.c:406-408`.

### 7.3 What actually gets drawn

```c
	if (ps->root_image) {
		ps->backend_data->ops->compose(ps->backend_data, ps->root_image,
		                               (coord_t){0}, NULL, (coord_t){.x = ps->root_width, .y = ps->root_height},
		                               &reg_paint, &reg_visible, true);
	} else {
		ps->backend_data->ops->fill(ps->backend_data, (struct color){0, 0, 0, 1},
		                            &reg_paint);
	}
```
(`src/backend/backend.c:225-232`)

* **With a wallpaper:** `image_dst = (0,0)`, `mask_dst = (root_width, root_height)`, `lerp = true`.
  So in `gl_compose` `mask_offset = (root_width, root_height)` and the `lerp` block rescales the
  first rect's texture coordinates from screen space onto `[0, inner->width] × [0, inner->height]`
  — i.e. in this fork **the wallpaper is stretched to fill the screen** rather than tiled
  (subject to the "first rect only" bug of §4.3, which makes the remaining damage rects tile
  instead — a visible inconsistency when the damage region has more than one rect and the
  wallpaper is not already screen-sized).
* **Without a wallpaper:** `gl_fill` with `struct color {red=0, green=0, blue=0, alpha=1}` —
  **opaque black** over `reg_paint`, via `fill_shader` into `back_fbo` (§3.6).

`get_root_tile` (`src/render.c:438-495`) belongs to the **legacy** path (`ps->root_tile_paint`,
XRender pictures, the `0x8080`-grey 1×1 fill, `paint_bind_tex`). It is not used by the new
backend, though `root_damaged` still calls `free_root_tile()` on it. For reference, its
no-wallpaper fallback is a repeating 1×1 pixmap filled with
`col.red = col.green = col.blue = 0x8080; col.alpha = 0xffff;` (i.e. 50 % grey) — **different**
from the new backend's black.

---

## 8. Error handling, extension queries, GL/GLSL version

### 8.1 `gl_check_err`

```c
static inline void gl_check_err_(const char *func, int line) {
	GLenum err = GL_NO_ERROR;

	while (GL_NO_ERROR != (err = glGetError())) {
		const char *errtext = gl_get_err_str(err);
		if (errtext) {
			log_printf(tls_logger, LOG_LEVEL_ERROR, func,
			           "GLX error at line %d: %s", line, errtext);
		} else {
			log_printf(tls_logger, LOG_LEVEL_ERROR, func,
			           "GLX error at line %d: %d", line, err);
		}
	}
}

static inline void gl_clear_err(void) {
	while (glGetError() != GL_NO_ERROR)
		;
}

#define gl_check_err() gl_check_err_(__func__, __LINE__)
```
(`gl_common.h:219-239`)

Purely diagnostic — it never changes control flow. `gl_get_err_str` (`gl_common.h:192-212`)
covers `GL_NO_ERROR`, `GL_INVALID_ENUM`, `GL_INVALID_VALUE`, `GL_INVALID_OPERATION`,
`GL_INVALID_FRAMEBUFFER_OPERATION`, `GL_OUT_OF_MEMORY`, `GL_STACK_UNDERFLOW`,
`GL_STACK_OVERFLOW` and the `GL_FRAMEBUFFER_*` completeness codes.

Call sites in the hot path: end of `_gl_compose` (`gl_common.c:479`), end of `_gl_fill`
(`:706`), end of `gl_image_decouple` (`:1085`), `gl_release_image_inner` (`:758`),
`glx_bind_pixmap` (`glx.c:452`). **`gl_present` does not call it.**

`gl_check_fb_complete_` (`gl_common.h:244-261`) wraps `glCheckFramebufferStatus` and returns a
`bool`; it *is* checked in `gl_init` (`gl_common.c:936-938`) but only logged in
`gl_average_texture_color` (`:225`) and `gl_image_decouple` (`:1024`).

### 8.2 `gl_has_extension` vs `glx_has_extension`

```c
static inline bool gl_has_extension(const char *ext) {
	int nexts = 0;
	glGetIntegerv(GL_NUM_EXTENSIONS, &nexts);
	for (int i = 0; i < nexts || !nexts; i++) {
		const char *exti = (const char *)glGetStringi(GL_EXTENSIONS, (GLuint)i);
		if (exti == NULL) {
			break;
		}
		if (strcmp(ext, exti) == 0) {
			return true;
		}
	}
	gl_clear_err();
	log_info("Missing GL extension %s.", ext);
	return false;
}
```
(`gl_common.h:268-283`)

Indexed `glGetStringi(GL_EXTENSIONS, i)` — the core-profile way. The `|| !nexts` clause lets it
probe blindly (relying on the `GL_INVALID_VALUE` + NULL return) if `GL_NUM_EXTENSIONS` came back
0, which is why it calls `gl_clear_err()` on the miss path.

Used for exactly two GL extensions, at the end of `gl_init`:

```c
	gd->has_robustness = gl_has_extension("GL_ARB_robustness");
	gd->has_egl_image_storage = gl_has_extension("GL_EXT_EGL_image_storage");
```
(`gl_common.c:954-955`) — `has_egl_image_storage` is only consumed by the EGL backend
(`src/backend/gl/egl.c`); `has_robustness` gates `gl_device_status`.

GLX extension strings use the separate string-splitting `glx_has_extension`
(`glx.c:559-588`, §1.3).

Vendor sniff (affects `glFinish` in `glx_present`):
```c
	const char *vendor = (const char *)glGetString(GL_VENDOR);
	log_debug("GL_VENDOR = %s", vendor);
	if (strcmp(vendor, "NVIDIA Corporation") == 0) {
		log_info("GL vendor is NVIDIA, don't use glFinish");
		gd->is_nvidia = true;
	} else {
		gd->is_nvidia = false;
	}
```
(`gl_common.c:946-953`) — exact string comparison.

`glx_diagnostics` (`glx.c:487-524`) additionally reads `glXGetClientString(GLX_VENDOR)`,
`glGetString(GL_VENDOR)`, `glGetString(GL_RENDERER)`, matches the renderer against
`{"llvmpipe", "SWR", "softpipe"}` when the GLX vendor is exactly `"Mesa Project and SGI"`, and
consults `glXQueryCurrentRendererIntegerMESA(GLX_RENDERER_ACCELERATED_MESA, ...)` when
available. Diagnostics only.

### 8.3 Required version / profile

* **Context:** OpenGL **3.3 core profile**, direct, with `GLX_LOSE_CONTEXT_ON_RESET_ARB` when
  `GLX_ARB_create_context_robustness` is present (§1.4). No forward-compatible or debug flag.
* **GLSL:** every shader string is built with
  ```c
  #define GLSL(version, ...) "#version " #version "\n" #__VA_ARGS__
  ```
  (`gl_common.h:288`) and every shader in `shaders.c` uses `GLSL(330, ...)`, so the source
  begins `#version 330\n`. `#version 330` with no profile token means **core**.
* **Consequences the port must be aware of** (these are the source as-is, not mistakes to fix
  silently): the fragment shaders write `gl_FragColor` and call `texture2D(...)`, neither of
  which exists in GLSL 330 core. `shadow_colorization_frag` is the only one that declares a
  proper `out vec4 out_color`. Real drivers (Mesa, NVIDIA) accept `gl_FragColor` in a core
  context in practice; a stricter validator will reject it. A `glow`-based port must either
  reproduce the shaders verbatim and accept the driver's leniency, or replace `gl_FragColor`
  with a declared `out` (and `texture2D` with `texture`) while keeping the math identical.
* **Preprocessor side effects of `GLSL()`:** C comments are removed in translation phase 3, so
  every `//` comment in these shaders **never reaches GLSL**; and stringification collapses all
  runs of whitespace (newlines included) into single spaces, so each shader arrives at the
  driver as `#version 330\n` followed by a **single long line**. When re-typing these in Rust,
  either strip the comments or keep real newlines — a `//` comment on a single-line shader would
  swallow the rest of the program.
* No `GL_ARB_*` features beyond core 3.3 are required. `glBindFragDataLocation`,
  `glGenVertexArrays`, `glGetStringi`, `glBlendColor`, `glDrawBuffer`, `glFramebufferTexture2D`,
  `glCheckFramebufferStatus`, `glTexParameteriv(GL_TEXTURE_BORDER_COLOR)` are all core 3.3.
  `glGetGraphicsResetStatusARB` needs `GL_ARB_robustness` (guarded).

### 8.4 Shader compilation / linking

`gl_create_shader` (`gl_common.c:25-64`): `glCreateShader`, `glShaderSource(shader, 1, &str, NULL)`,
`glCompileShader`, check `GL_COMPILE_STATUS`, log `glGetShaderInfoLog` on failure, delete on
failure, `gl_check_err()`.

`gl_create_program` (`gl_common.c:66-109`): `glCreateProgram`, attach all, `glLinkProgram`,
check `GL_LINK_STATUS`, log `glGetProgramInfoLog`; **always detaches** all shaders afterwards
(`:97-101`), deletes the program on failure.

`gl_create_program_from_strv` (`gl_common.c:115-150`) compiles NULL-terminated arrays of
vertex and fragment sources into one program and deletes every shader object afterwards.

No attribute locations are bound explicitly — the shaders use
`layout(location = 0) in vec2 coord;` / `layout(location = 1) in vec2 in_texcoord;`, matching
`vert_coord_loc = 0` / `vert_in_texcoord_loc = 1` (`gl_common.h:285-286`).

---

## Appendix A — `src/backend/gl/shaders.c`, complete and verbatim

The file is wrapped in `// clang-format off` (line 3) / `// clang-format on` (line 219).

`dummy_frag` — `shaders.c:4-10` (**the fragment shader actually used for `present_prog`**):
```c
const char dummy_frag[] = GLSL(330,
	uniform sampler2D tex;
	in vec2 texcoord;
	void main() {
		gl_FragColor = texelFetch(tex, ivec2(texcoord.xy), 0);
	}
);
```

`present_frag` — `shaders.c:12-19` (**unused in this build**; needs `dither_glsl` linked in):
```c
const char present_frag[] = GLSL(330,
	uniform sampler2D tex;
	in vec2 texcoord;
	vec4 dither(vec4, vec2);
	void main() {
		gl_FragColor = dither(texelFetch(tex, ivec2(texcoord.xy), 0), texcoord);
	}
);
```

`copy_with_mask_frag` — `shaders.c:21-28` (declared in `gl_common.h:291`; not referenced by
`gl_common.c`, `glx.c` or `blur.c`):
```c
const char copy_with_mask_frag[] = GLSL(330,
	uniform sampler2D tex;
	in vec2 texcoord;
	float mask_factor();
	void main() {
		gl_FragColor = texelFetch(tex, ivec2(texcoord.xy), 0) * mask_factor();
	}
);
```

`fill_frag` — `shaders.c:30-35`:
```c
const char fill_frag[] = GLSL(330,
	uniform vec4 color;
	void main() {
		gl_FragColor = color;
	}
);
```

`fill_vert` — `shaders.c:37-43`:
```c
const char fill_vert[] = GLSL(330,
	layout(location = 0) in vec2 in_coord;
	uniform mat4 projection;
	void main() {
		gl_Position = projection * vec4(in_coord, 0, 1);
	}
);
```

`interpolating_frag` — `shaders.c:45-51` (brightness downscale; note `texture2D(...)` with a
third argument, which is a GLSL bias overload that does not exist for `texture2D(sampler2D, vec2)`
in core — another driver-leniency dependency):
```c
const char interpolating_frag[] = GLSL(330,
	uniform sampler2D tex;
	in vec2 texcoord;
	void main() {
		gl_FragColor = vec4(texture2D(tex, vec2(texcoord.xy), 0).rgb, 1);
	}
);
```

`interpolating_vert` — `shaders.c:53-63` (the only shader that normalizes texcoords, via
`texsize`):
```c
const char interpolating_vert[] = GLSL(330,
	uniform mat4 projection;
	uniform vec2 texsize;
	layout(location = 0) in vec2 in_coord;
	layout(location = 1) in vec2 in_texcoord;
	out vec2 texcoord;
	void main() {
		gl_Position = projection * vec4(in_coord, 0, 1);
		texcoord = in_texcoord / texsize;
	}
);
```

`masking_glsl` — `shaders.c:64-91` (provides `mask_factor()` for the win shader):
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
Behaviour with `mask == NULL` (the window/root compose path): `mask_tex` is the 1×1 white
`default_mask_texture`, so `mask_size = (1,1)`; `mask_offset` is `(widthb, heightb)` (§4.3);
`mask_corner_radius = 0` and `mask_inverted = false`. `texture2D` on a `GL_REPEAT` 1×1 texture
returns `1.0` for any coordinate, so `mask_factor() == 1.0`. **The nonsensical `mask_offset`
value is harmless only because the mask is 1×1 and repeating.**

`win_shader_glsl` — `shaders.c:92-153` (the core window shader; has `main()`):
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

Corner-radius semantics with `corner_radius = 16`: `outer_size = textureSize(tex, 0)` is the
**pixmap** size; `texcoord` is a pixel coordinate in pixmap space (or the lerp-rescaled one).
`rect_distance` is the SDF to the rounded rect, so a 1-pixel antialias ramp via
`clamp(rect_distance, 0, 1)`. The "border color" is sampled at `texture(tex, vec2(0.0, 0.5))` —
i.e. the **normalized** coordinate (0, 0.5), the middle of the left edge of the pixmap, which
with `GL_NEAREST` is one specific texel.

`win_shader_default` — `shaders.c:155-163` (the `source` third fragment stage; defines
`window_shader()`):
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

`present_vertex_shader` — `shaders.c:165-173` (used by `present_prog`, `shadow_shader`):
```c
const char present_vertex_shader[] = GLSL(330,
	uniform mat4 projection;
	layout(location = 0) in vec2 coord;
	out vec2 texcoord;
	void main() {
		gl_Position = projection * vec4(coord, 0, 1);
		texcoord = coord;
	}
);
```

`vertex_shader` — `shaders.c:174-185` (**the vertex shader for every window shader program**):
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
`scale` has a GLSL default initializer of `1.0` and is **never set** by the compose path, so
`gl_Position.w == 1`. `texorig` is never set → `(0,0)`. (Both are used by `blur.c` through
`gl_blur_shader_t::scale_loc` / `texorig_loc`.)

`dither_glsl` — `shaders.c:186-208` (**unused in this build**, since `present_prog` links
`dummy_frag`):
```c
const char dither_glsl[] = GLSL(330,
	// Stolen from: https://www.shadertoy.com/view/7sfXDn
	float bayer2(vec2 a) {
		a = floor(a);
		return fract(a.x / 2. + a.y * a.y * .75);
	}
	// 16 * 16 is 2^8, so in total we have equivalent of 16-bit
	// color depth, should be enough?
	float bayer(vec2 a16) {
		vec2  a8 = a16 * .5;
		vec2  a4 =  a8 * .5;
		vec2  a2 =  a4 * .5;
		float bayer32 = ((bayer2(a2) * .25 + bayer2( a4))
		                             * .25 + bayer2( a8))
		                             * .25 + bayer2(a16);
		return bayer32;
	}
	vec4 dither(vec4 c, vec2 coord) {
		vec4 residual = mod(c, 1.0 / 255.0);
		vec4 dithered = vec4(greaterThan(residual, vec4(1e-4)));
		return vec4(c + dithered * bayer(coord) / 255.0);
	}
);
```

`shadow_colorization_frag` — `shaders.c:209-218` (shadow path, disabled here; the only shader
with an explicit `out`):
```c
const char shadow_colorization_frag[] = GLSL(330,
	uniform vec4 color;
	uniform sampler2D tex;
	in vec2 texcoord;
	out vec4 out_color;
	void main() {
		vec4 c = texelFetch(tex, ivec2(texcoord), 0);
		out_color = c.r * color;
	}
);
```

Blur shaders live in `src/backend/gl/blur.c` (not `shaders.c`) and are entirely unused with
`blur-method = none`.

---

## Appendix B — one-frame call graph (this configuration)

```
draw_callback_impl                                  src/picom.c
  └─ per-window spring animation → w->g, w->widthb/heightb,
     w->bounding_shape, w->animation_progress            picom.c:611-780
  └─ paint_all_new(ps, bottom, false)                    picom.c:1502
       gl_device_status                                  backend.c:130
       get_damage(ps, false) → glx_buffer_age            backend.c:149 / glx.c:476
       reg_paint = copy(reg_damage)                       backend.c:205-208
       reg_visible = screen_reg - t->reg_ignore           backend.c:212-219
       compose(root_image, (0,0), NULL, (rw,rh), reg_paint, lerp=true)
         └─ gl_compose → x_rect_to_coords → lerp → _gl_compose(back_fbo)
            (or gl_fill black if no wallpaper)            backend.c:225-232
       for w in bottom..top:
         reg_bound / reg_bound_no_corner                  backend.c:247-249
         win_bind_mask (corner_radius != 0)               backend.c:251-253
         reg_paint_in_bound = reg_bound ∩ reg_paint       backend.c:259
         [blur: skipped]   [shadow: skipped]
         set_image_property OPACITY / CORNER_RADIUS /
           BORDER_WIDTH / CUSTOM_SHADER=NULL              backend.c:372-405
         if opacity*MAX_ALPHA < 1 → skip                  backend.c:407-411
         if !animating:  compose(win_image, (g.x,g.y), NULL,
                                 (g.x+widthb, g.y+heightb),
                                 reg_paint_in_bound, lerp=true)
         else: process_window_for_painting × 1 or 2
                 └─ default_clone_image
                 └─ set OPACITY = additional_alpha * w->opacity
                 └─ image_op APPLY_ALPHA 1.0
                      └─ gl_image_decouple (RGBA8 copy via present_prog)
                      └─ gl_image_apply_alpha (GL_ZERO/GL_CONSTANT_ALPHA fill)
                 └─ compose(clone, ..., lerp=true)
                 └─ gl_release_image
       damage ring head-- ; clear new head                backend.c:459-464
       glx_present(&reg_damage)                           backend.c:469
         └─ gl_present: quad per damage rect, back_texture → fb 0
         └─ glXSwapBuffers(display, overlay|root)
         └─ glFinish() unless GL_VENDOR == "NVIDIA Corporation"
```

## Appendix C — checklist of fork-specific deviations from upstream picom

1. `compose` takes a trailing `bool lerp`; `mask_dst` doubles as the destination bottom-right
   corner (`backend.h:182-184`, `backend.c:63-64`, `266-267`).
2. Animation scaling is implemented by rewriting texture coordinates in `gl_compose`
   (`gl_common.c:578-583`), **not** by resizing the image. There is no `IMAGE_OP_RESIZE*`.
3. The `lerp` loop bound is `i < 16`, so only the first damage rect of each compose call is
   rescaled (`gl_common.c:579`).
4. `x_rect_to_coords`'s `image_dst.y` adjustment was reformatted and uses the pixmap height as
   `extent_height` even when the destination is scaled (`gl_common.c:496-497`, `575-576`).
5. `ESETROOT_PMAP_ID` is absent from `background_props_str` (`src/x.c:633-637`).
6. `backend_operations` gained an unused `_compose` slot (`backend.h:186-188`).
7. The window-image opacity/animation interplay in `paint_all_new` (`backend.c:413-451`) and
   `process_window_for_painting` (`backend.c:51-101`) — including the per-frame
   `gl_image_decouple` — is fork-specific.
8. `w->old_win_image` and the "previous frame" cross-fade (`src/win.c:728-741`,
   `backend.c:420-445`, `backend.c:389-399`) are fork additions.
