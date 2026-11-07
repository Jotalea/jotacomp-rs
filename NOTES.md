# NOTES — verified behaviour, decisions, discrepancies

This file is the contract for the Rust rewrite. Every behavioural claim below was read from
the C on branch `jota` at `8abeacf` (the release build the owner runs is `vgit-7834d`, one commit
earlier: `7834dd3`; the difference, "debloat", only removes code). Line numbers are for `8abeacf`.

The long-form, per-topic references (7,700 lines, every claim cited) live in `notes/`:

| file | covers |
|---|---|
| `notes/notes_animation.md` | fade stepping, spring integrator, animation init/termination, damage during animation (written by hand from `picom.c`/`win.c`) |
| `notes/notes_opacity_focus.md` | opacity precedence + truth table, focus logic, `active_win` resolution, leader groups, client detection, window types |
| `notes/notes_rules.md` | the `c2` rule language as used by `picom.conf`, caching, invalidation, `opacity-rule` ordering |
| `notes/notes_lifecycle_events.md` | `WSTATE_*`/`WIN_FLAGS_*`, every `managed_win` field, lifecycle functions, every X event handler and event mask, stacking, damage, pixmaps, the recent-commit analysis |
| `notes/notes_corners_blur_unredir.md` | blur applicability + dual-Kawase pipeline, rounded corners, unredirect, vsync/pacing, startup and per-frame order |
| `notes/notes_gl_backend.md` | GLX context/TFP, `gl_init`, all shaders verbatim, compose coordinate layout, animation scaling, `paint_all_new` walk-through, root background |

Known errors in those documents (found on cross-check; the statements below win):
- `notes_corners_blur_unredir.md` §D.3 says `gl_present` dithers. It does not: `present_prog`
  links `dummy_frag` (`gl_common.c:885-887`); `present_frag`/`dither_glsl` are dead.
- `notes_lifecycle_events.md` says `track_atom_lst` is empty. It is not: `c2_l_postprocess`
  adds every non-predefined property target (`c2.c:1019-1043`), so for this config it holds
  `_NET_WM_STATE` (from `shadow-exclude`, parsed even though shadows are off) and
  `_GTK_FRAME_EXTENTS` (from `blur-background-exclude`). A `PropertyNotify` for either sets
  `WIN_FLAGS_FACTOR_CHANGED` (`event.c:561-577`).
- `notes_gl_backend.md` §4.3 item 2 worries that `extent_height = inner->height` breaks the
  vertical mapping. Working the algebra with `y_inverted = true` (always true for TFP images on
  Mesa/Intel): `ty = y - g.y` in top-down pixmap space, then the `lerp` scales it by
  `inner->height / heightb`. That is the correct nearest-neighbour stretch; no bug there.

## 1. Spec vs C: where the spec (REWRITE_SPEC.md) is wrong and the C wins

| spec says | C does | consequence |
|---|---|---|
| §4.7 blur "expected inactive"; M9 optional | `blur:` block reads only `method`/`strength` (`config_libconfig.c:458-470`); nested `background=false` is never looked up; `blur_method = DUAL_KAWASE`; `wintype.blur_background = true` for all types (`options.c:617`, `config.c:419-422`); `win_determine_blur_background` sets `w->blur_background` unless excluded (`win.c:1287-1306`); `paint_all_new` blurs iff `blur_background && mode == WMODE_TRANS` (`backend.c:269-271`). With active-opacity 0.99 / inactive 0.9 nearly every window is `WMODE_TRANS`. | **Dual-Kawase blur (strength 16: 5 iterations, offset 4.5, expand 321 px) is REQUIRED.** M9 is promoted into the mandatory path (see §6 milestones). |
| §4.3 "integrated on each animation step (animation-delta = 10 ms)" | `animation_delta` is parsed by nobody (`grep animation_delta src/` is empty). The integrator uses wall-clock `delta_secs = (now - animation_time)/1000` per frame (`picom.c:606`); the animation timer is armed with timeout 0 (`picom.c:1494`), so frames run as fast as the blocking `present` allows. | Variable-dt integration paced by vsync. First step of every animation has dt = 0. |
| §4.3 `stiffness = 350.0` | The libconfig key the C reads is `animation-stiffness-in-tag` (`config_libconfig.c:379`); `animation-stiffness` in `picom.conf` is silently ignored, so `animation_stiffness` stays at its default **200** (`config.c:513`). Dampening 18, mass 1 and clamping false are read correctly. Confirmed by the traced C build: open-zoom overshoot is ≈7.5 % (ζ ≈ 0.64), not the 18 % that 350 would give. | `ANIMATION_STIFFNESS = 200`. To get what the config *intended*, the owner would have to rename the key in the C config too; parity means 200. |
| §4.3 "destination positions use the monitor geometry (randr_mon_*)" | For `zoom` the monitor centre is computed but unused (`win.c:592-602`); it only feeds FLYIN/MINIMIZE/SLIDE_*_CENTER. Monitor lookup is X-containment only (`win.c:2593`, commit 44cfa0b). | Port `win_update_monitor` and the centre computation (cheap), but zoom ignores them. |
| §4.8 unredir "re-redirect ... must not flicker"; §4.8/§9 mention a delay | No `unredir-if-possible-delay` exists in this fork (no field, no parser, no timer). Unredirect is immediate in `paint_preprocess`; it tears down the GL backend (`unredirect`, `picom.c:1302-1327`) and `redirect_start` rebuilds it. | No timer. With active-opacity 0.99 a raw-focused fullscreen window is `WMODE_TRANS` and never unredirects; only `_NET_WM_BYPASS_COMPOSITOR=1`, an opaque `_NET_WM_WINDOW_OPACITY`, or "focused-by-rule but not raw-focused" windows unredirect (`notes_corners_blur_unredir.md` §C.4). |
| §4.5 "detect-rounded-corners ... treated specially" | `w->rounded_corners` is computed (`win.c:2104-2106`) but only read by the c2 `rounded_corners` predicate, which no rule uses. | No effect; do not port beyond the field. |
| §4.4 `frame-opacity` default | The option does not exist in this fork. `win_calc_mode` has no frame-opacity clause. | Nothing to port. |
| §4.4 "detect-client-opacity → honor client property" | `win_update_opacity_prop` (`win.c:2123-2140`) probes the frame, then the client unconditionally (the option test is inverted vs upstream and harmless with the option on). | Always read frame then client. |
| §4.1 `experimental-backends = true` | Read by nothing; `legacy_backends` defaults false. | New backend path is simply the only path. |
| §4.9 `_NET_WM_STATE@:32a *= 'S'` "contains" over the list | Tests **only element [0]** of `_NET_WM_STATE` (`c2.c:1456-1465`); atom → name via `xcb_get_atom_name`. | Only matters for `shadow-exclude` (dead), but the atom is tracked (see above). |
| §4.9 `_GTK_FRAME_EXTENTS@:c` "property exists" | Exists **and** has type CARDINAL, read on the **client** window (`@` selects the client, `c2.c:1323`). | Used by `blur-background-exclude`: GTK CSD windows are not blurred. |
| §4.9 `focused` predicate | `win_is_focused_raw` (`c2.c:1360-1362`): mapped and `ps->active_win == w`. Not `w->focused`, so `focus-exclude` does not affect it. | `code` focused → opacity-rule 90 (0.90, not active-opacity 0.99); unfocused → 0.80. |
| §3 "`unredir` conditions incl. is_focused" | No focus term (`picom.c:918-923`). | — |
| §4.3 "Windows matching animation-exclude skip animation entirely" | Only the map/configure path checks `animation-exclude` (`win_should_animate`, `win.c:678`). `unmap_win_start` initialises the zoom-out for every window (`win.c:2515-2517`); it only *runs* for windows that get destroyed (`win_is_mapped_in_x` excludes UNMAPPING, includes DESTROYING, `win.c:2987`). | Closing Polybar or slop zooms out; mapping them does not zoom in. i3 workspace switches (unmap without destroy) never zoom out for anyone; they fade only. |
| §4.2 fade "interacts with animations" | Independent: fade ticks every 10 ms on its own timer; when an animation terminates (`progress ≥ 0.999999999`) opacity is snapped to target (`picom.c:770-777`). Close = zoom-out reaches 0×0 after ≈126 ms and snaps opacity 0 → destroyed; the 250 ms fade-out is cut short. | Reproduce exactly (see `notes_animation.md` §3, §6). |
| §7 "screenshots compare ... 2% fuzz" | Blur + nearest-neighbour animation scaling make single-frame diffs noisy while animating; steady-state frames are deterministic. | Tolerance: steady-state `compare -metric AE -fuzz 2%` must report 0 differing pixels outside blurred regions; blurred regions compared with `-fuzz 4%` (linear filtering across drivers). Animation traces compared numerically, not by screenshot. |

Live-system discrepancy (not a spec error): `~/.config/picom/picom.conf` on the owner's machine
differs from the repo `picom.conf` by dead shadow values and one extra
`rounded-corners-exclude` entry, `class_g = 'dunst'`. The rewrite follows the repo file as the
spec says; adding dunst is a one-line change in `config.rs`.

## 2. Verified behaviour summary (the parts that drive the design)

### 2.1 Opacity target (`win_calc_opacity_target`, `win.c:1043-1080`)
```
UNMAPPED | UNMAPPING | DESTROYING                      → 0
else if has_opacity_prop (_NET_WM_WINDOW_OPACITY, frame then client) → prop/0xffffffff
else if opacity_is_set (first matching opacity-rule, config order)   → rule/100
else if raw_focused (mapped && active_win == w)                     → 0.99
else if !w.focused                                                  → 0.90
else                                                                → 1.0
```
`inactive-opacity-override` is false → never applies. Truth table and `code`/Polybar cases:
`notes_opacity_focus.md` §1.6-1.7.

### 2.2 `w.focused` (`win_update_focused`, `win.c:133-156`) — OR of
raw focus | `wintype.focus` (true for every type except unknown/normal/utility, `config.c:399-418`)
| `wmwin` (no descendant with `WM_STATE` and not override-redirect) | (`base.id == client_win && !wmwin`,
i.e. override-redirect or unreparented client) | mapped and matches `focus-exclude` |
`track_leader && leader(w) == active_leader`. Group members become opaque (1.0), not 0.99.

### 2.3 Active window
`_NET_ACTIVE_WINDOW` on root → `find_managed_win` → `find_toplevel` (frame whose `client_win`
matches; i3 sets the client id) → `find_managed_window_or_parent` (query-tree walk). Never
unfocuses; cleared only when the active window is destroyed. Re-read on every main-loop
iteration where `pending_updates` is set (the `XGetInputFocus` guard compares client vs frame id,
so it effectively always re-reads). FocusIn/Out are not even selected.

### 2.4 Mode (`win_calc_mode`, `win.c:999-1027`)
`opacity < 1 → TRANS`; else if frame visual has alpha: no client → TRANS; client visual alpha →
TRANS; frame exists (frame extents non-zero) → FRAME_TRANS; else SOLID.

### 2.5 Rules actually needed (`notes_rules.md` appendix)
`class_g` = `WM_CLASS[1]` of the **client**, exact, case-sensitive; NULL field → leaf error →
false (true when negated). `name` = `_NET_WM_NAME[0]` else `WM_NAME[0]` of the client.
`window_type` = `WINTYPES[w.window_type]`. `focused` = raw focus. `A && B` short-circuits.
`opacity-rule`: first match in file order wins; value/100.

Lists and where they are evaluated/cached: `notes_rules.md` §5. Re-evaluation trigger is
`win_on_factor_change` (`win.c:1356-1380`) which runs, in order: focused → (shadow) → blur →
rounded corners → mode → opacity rule → unredir-exclude (if VIEWABLE) → fade-exclude → opacity
target → `reg_ignore_valid = false`.

### 2.6 Window type
First `_NET_WM_WINDOW_TYPE` atom (property order) matching the 14 known types; none →
NORMAL if override-redirect or no `WM_TRANSIENT_FOR`, else DIALOG (`win.c:1417-1423`). Read from
the client window.

### 2.7 Lifecycle
State table, flag processing order, event handlers and masks: `notes_lifecycle_events.md` §1-4.
Critical section per frame (`handle_pending_updates`, `picom.c:1393-1443`): grab server → drain
queued events → `fill_win` new windows → root flags → `win_process_update_flags` for all →
focus recheck → `win_process_image_flags` for all → ungrab. Then first-frame fade skip →
`paint_preprocess` → (re-run once if it just redirected) → arm timers → `paint_all_new`.

### 2.8 Fade and animation stepping
`notes_animation.md` §2-§4 (hand-verified). Summary: fade = integer 10 ms ticks, ±0.04, one-shot
timer; animation = spring `a = (k(dest-q) - c v)/m` per component with wall-clock dt, no clamping,
w/h floored at 0, geometry rounded into `w.g`, `progress` monotone, termination at
`≥ 0.999999999` snaps velocities and opacity.

### 2.9 Painting
`paint_all_new` (`backend.c:129-472`): damage = union of the last `buffer_age` ring entries
(ring size 5) grown by `321 × stacking_rank` for blur; background = root pixmap stretched (see
deviations) or opaque black; per window bottom→top: bind mask if shaped or radius ≠ 0; blur
(`WMODE_TRANS` only, opacity ramped with fade state); set opacity/corner radius/border width;
compose scaled into `(g.x, g.y)–(g.x+widthb, g.y+heightb)`; animating windows go through
`process_window_for_painting` with the extra alpha rules of `notes_animation.md` §5; advance ring;
present (blit damage rects, `glXSwapBuffers`, `glFinish`).

### 2.10 GL contract
GL 3.3 core, direct, robustness reset strategy; `#version 330` shaders using `gl_FragColor`/
`texture2D` (Mesa accepts them; kept verbatim); premultiplied blend `(ONE, ONE_MINUS_SRC_ALPHA)`;
max-viewport ortho; `back_fbo` RGB8 never cleared (only damaged rects are rewritten — the
`<damage-note>` invariant); vertex attribs are `GL_INT` converted to float, texcoords in pixels;
window textures NEAREST/REPEAT; TFP bound once per pixmap with `GLX_FRONT_LEFT_EXT`; swap
interval MESA→SGI→EXT.

### 2.11 OpenGL 2.1 fallback (`Profile::Compat21`)
Context creation tries 3.3 core, then 2.1 through `glXCreateContextAttribsARB` (no profile
mask: it is only defined for 3.2+), then `glXCreateNewContext` when `GLX_ARB_create_context`
is missing; `JOTACOMP_GL_COMPAT=1` skips the 3.3 attempt. The Core33 path is byte-for-byte the
old one (VAO, `GL_RED` masks, `GL_CLAMP_TO_BORDER`, `DRAW_FRAMEBUFFER`, verbatim 330 shaders).
Compat21 differs only in what GL 2.1 / GLES-class hardware cannot do, and each substitution
is pixel-identical (verified: Xephyr/llvmpipe screenshots of the same scene under Core33,
forced Compat21, and `MESA_GL_VERSION_OVERRIDE=2.1` compare with AE = 0):
- `shaders_compat.rs`: GLSL 1.20. `texelFetch(tex, ivec2(p))` → `texture2D(tex, p / size)` on a
  NEAREST texture (same texel at pixel centres); `textureSize` → `tex_size`/`mask_size`
  uniforms; `layout(location)` → `glBindAttribLocation`; `out_color` → `gl_FragColor`. The
  sampler coordinate `uv` is computed in the vertex shader (`uv_scale` folds `pixel_norm`
  and the `2/scale`, `1/(2 scale)` blur factors) so the fragment stage never multiplies
  pixel coordinates — Mali-400/450 fragment ALUs are fp16 only.
- No VAO: `Geometry::bind_for_draw` re-specifies the attribute pointers before each draw.
- Masks are RGBA (rendering into a single-channel attachment is not guaranteed complete on
  2.1; `.r` is read as before) and CLAMP_TO_EDGE; the transparent-black border of
  `GL_CLAMP_TO_BORDER` is emulated in `mask_factor()` when `mask_has_border` is set (only
  `make_mask` images; the 1×1 default mask keeps REPEAT semantics).
- Window textures clamp instead of repeating (nothing samples outside; NPOT + REPEAT is a
  software path on GMA/R300/Mali).
- The `brightness` sampler unit gets an explicit 1×1 black texture (Core33 samples an unbound
  unit as (0,0,0,1); the fallback does the same on purpose rather than by accident).
- `present` toggles the back texture to NEAREST for the blit and back to LINEAR (the first
  Kawase downsample pass relies on bilinear taps).
Requirements: GL 2.1, `GL_ARB_framebuffer_object` (Mesa exposes it on every gallium driver,
including lima), `GLX_EXT_texture_from_pixmap`. `GL_ARB_texture_non_power_of_two` absent
only logs a warning. Not attempted: GLES 2.0 over EGL — lima exposes desktop GL 2.1 through
GLX on Xorg, so the same code path serves Mali-400/450.

## 3. Intentional deviations (documented, believed invisible)

1. **`lerp` applied to every rect** in `compose`, not only the first (`gl_common.c:578-583`
   loops `i < 16`). The C draws rects 2..n of an animating window with unscaled texture
   coordinates, a visible glitch only when the window's paint region has several rects during a
   zoom. Fixed in the port. To reproduce the glitch instead, bound the loop at 16.
2. **No per-frame texture copy for animating windows.** `process_window_for_painting` clones the
   image and runs `IMAGE_OP_APPLY_ALPHA` with factor 1.0 (a numeric no-op) which forces a full
   texture copy every frame. The port composes `win_image` directly with
   `opacity = additional_alpha × w.opacity`; output is identical.
3. **FBConfig lookup cached per visual** (C re-queries on every bind). Deterministic.
4. **VAO/BOs allocated once**, not per draw call. Same draw state per call.
5. **`lerp_range` division-by-zero guard** (C would trap on `widthb == 0` with a non-zero border).
6. **RandR hotplug**: the C never calls `xcb_randr_select_input`, so monitor regions are read
   once at startup. The port selects RandR screen-change notifications and re-reads monitors
   (needed by M8); only affects behaviour after a monitor change.
7. **Root visual GLX sanity checks** (`GLX_USE_GL`, stencil, double buffer, RGBA via
   `glXGetConfig`) are replaced by requiring an FBConfig whose `GLX_VISUAL_ID` is the root
   visual; the context creation fails identically if none exists.
8. **Asserts**: the C is built with `-DNDEBUG`; every `assert` it violates on the normal path
   (listed in `notes_animation.md` §0, §3) is a no-op. The port never panics on those paths.
9. **`_NET_WM_BYPASS_COMPOSITOR` and `_NET_WM_STATE_FULLSCREEN`** are uncached blocking
   property reads per window per frame in the C (`win.c:2829`, `2951`). The port caches them and
   refreshes on `PropertyNotify` (both atoms are selected via `PROPERTY_CHANGE` on the client);
   the values seen per frame are the same.
10. **A window whose named pixmap could not be fetched is skipped, not drawn.** In the C,
    `win_bind_pixmap` failing on `xcb_composite_name_window_pixmap` leaves `PIXMAP_NONE` set
    without `IMAGE_ERROR`; `paint_all_new` then dereferences a NULL `win_image`
    (`backend.c:241-243` are asserts, compiled out) and **segfaults**. Reproduced with the C
    oracle in `tests/scenario_soak.sh` at iteration 326 (a redirect_start racing a window that
    was destroyed: "Failed to get named pixmap for window … " immediately followed by
    SIGSEGV). jotacomp's `paint_window` returns when there is no image; the window is drawn on
    the next frame once the pixmap is re-fetched.
11. **Signals.** picom handles `SIGUSR1` (reset) and `SIGINT` (quit) only. jotacomp also
    handles `SIGTERM`, so `pkill` and service stops unredirect the screen first; the C dies
    by the default disposition and leaves the screen redirected until the X server notices.
    Delivery uses a self-pipe polled next to the X connection, and the handlers are installed
    without `SA_RESTART` so `poll(2)` returns `EINTR`; a signal therefore takes effect while
    idle, not at the next X event.
12. **`SIGUSR1` and GPU-loss recovery rebuild the backend, not the session.** picom tears the
    session down and re-runs `session_init` (`picom.c:2261-2310`), reopening the X display,
    because it must re-read the config file. There is no config file here, so both paths call
    `unredirect()` (which releases every image and the GL context) and let the next
    `paint_preprocess` redirect again — the same cycle verified pixel-identical to the C in
    M7. This also avoids a race the C has: on re-init it may query the compositor selection
    before the server has torn down its own previous `reg_win`.
13. **A failed `redirect_start` is not fatal.** The C aborts `paint_preprocess` and exits. If
    the backend cannot be created (a GPU reset still settling), jotacomp logs, rolls the X-side
    redirection back so the screen draws normally without a compositor, and retries next frame.
14. **The compositor selection is per screen.** `_NET_WM_CM_S<screen>` is built from the
    screen number as `register_cm` does (`picom.c:1151-1174`); the earlier code hard-coded
    screen 0, which was wrong on a display like `:0.1`.
15. **The selection-owner window identifies itself as jotacomp.** The C sets `WM_NAME`,
    `_NET_WM_NAME`, `WM_ICON_NAME` and `WM_CLASS` on `reg_win` to "picom"
    (`register_cm`, `picom.c:1077-1107`). Claiming to be picom would be wrong, so those are
    "jotacomp" here. A script that detects the compositor by reading `WM_CLASS` off the
    owner of `_NET_WM_CM_S<screen>` will see "jotacomp" instead of "picom"; detection by
    selection ownership alone is unaffected. `COMPTON_VERSION` is not set at all.
16. **Unsafe code lives in two modules**: `ffi/` (Xlib/GLX) and `render/` (every `glow` call is
    `unsafe fn`). Both are documented with their invariants.

Deviations 17–27 are the `perf` branch (see `PERFORMANCE.md` for the audit they answer). Each
one was checked against the previous build with `tests/perf-scene.sh` on Xephyr/llvmpipe; all
are pixel-identical on `Core33` unless noted.

17. **A fence after `glXSwapBuffers`, not `glFinish`** (`render/mod.rs` `present`,
    `wait_previous_frame`). The C blocks the whole event loop until the GPU has drained, which
    on a GPU shared with a game or an encoder means waiting behind their work. The fence keeps
    the one-frame-in-flight rule; the main loop waits on it 1 ms at a time and handles events
    in between. `glFinish` remains the fallback without `GL_ARB_sync`.
18. **Opacity targets ≥ `OPACITY_SOLID_THRESHOLD` (0.99) become 1.0** (`win_calc_opacity_target`).
    With `active-opacity = 0.99` the C treats every focused window as `WMODE_TRANS`: a
    fullscreen game is never unredirected, gets a full blur behind it for a 1 % contribution,
    and nothing beneath it is culled. Visible difference: ≤ 2.5 of 255 levels on the focused
    window. The fullscreen scene unredirects; the C composites it.
19. **Blur damage expansion is per blurred window** (`paint.rs` `blur_expand`), not the whole
    damage grown by `expand × painted windows` twice (`backend.c:176-204`), which made any
    damage a full-screen repaint. Damage within `expand` of a blurred window changes that
    window's blur output within `expand` of it (presented) and reads `expand` further (painted).
20. **Only the current frame's damage is painted; the buffer-age-accumulated region (or the
    whole screen, when the age is unknown) is only presented** (`get_damage`). The back texture
    is persistent, so the C's repaint of the accumulated region was redundant. Without
    `GLX_EXT_buffer_age` the C repainted the whole screen every frame.
21. **Wallpaper and windows are clipped to `reg_visible`** (plus the blur-input region). The C
    computes `reg_visible` and ignores it in the GL backend.
22. **Each blurred window caches its blur result** (`render::blur::BlurTarget`): `blur_into`
    recomputes the part whose inputs lie inside the freshly painted region and `compose` draws
    the cache with the opacity and corner SDF. The C blurs into the back buffer over the whole
    paint region, reading beyond it from pixels that already hold the previous frame's final
    composite (the window leaks into its own blur; only invisible when everything is repainted).
    Plain rounded windows no longer get a mask texture (the C made one for every window with
    a radius); shaped windows still do. Blur passes at opacity 0 are skipped.
23. **`pending_updates` is set only when a `PropertyNotify` flags something** (the C set it for
    every one, so a browser's `_NET_WM_USER_TIME` update cost a server grab on the next frame);
    `ungrab_server` no longer round-trips; a bare `PropertyNotify` does not queue a frame;
    `win_on_win_size_change` no longer sets it (its callers refresh images themselves), which
    removes a grab per animation frame. `_GTK_FRAME_EXTENTS@:c` is read from the per-window
    cache of deviation 9 (the C fetched it on every `win_on_factor_change`); the three cached
    properties are requested together. `find_toplevel` is a map lookup.
24. **`DamageNotify` is resolved just before the frame** (`process_damage`): all
    subtract+fetch requests go out at once, replies are read afterwards. Windows that are not
    painted (off-screen, hidden tags) get their damage cleared without a fetch and are damaged
    whole when they become visible (`to_paint` change), as before.
25. **Scheduling**: `SCHED_RR 1`, else `nice -10`, else nothing (logged). picom does the same.
26. **`BLUR_ITERATIONS_COMPAT` (3) on the 2.1 fallback**, 5 on Core33. Visible: the blur is
    lighter on Mali/GMA-class hardware. `0` disables it there. The `expand` follows.
27. **The window interior is drawn by a trivial program** (`WIN_SHADER_SIMPLE_FRAG`: texel ×
    opacity); the full shader (SDF, border colour, brightness texel) only runs on the corner
    squares and the border band, where `default_post_processing` is not the identity. Only for
    unstretched images, so the first-rect lerp of deviation 1 is unchanged.
28. **Unredirected animations step at ~60 Hz** instead of spinning (§7's tail quirk, while
    unredirected only; redirected, `present` paces them as before).

Not from the C at all: `--perf` / `JOTACOMP_PERF=1` logs per-frame timings (CPU stages, a
`GL_ARB_timer_query` GPU time read a frame later, grabs, damage fetches, painted/presented
fraction) every 120 frames; `JOTACOMP_GL_DEBUG=1` restores the `glGetError` sweep after every
draw (each one is a pipeline sync on threaded drivers, so it is off by default).

## 4. Things deliberately NOT ported (dead in this configuration)
Shadows and shadow shaders; brightness/`max-brightness` path; dim; invert-color; custom window
shaders; legacy backends and `vsync.c`; D-Bus; `ANIM_PREV_TAG`/`ANIM_SPECIAL_MINIMIZE`/`ANIM_FADE`
branches (never set after commit d6197fa); `selmon_center_*`; `dither`; `use-damage=false` path;
`blur-background-frame` (false → `WMODE_FRAME_TRANS` windows get no blur) and `blur-background-fixed`
(never read); `w->rounded_corners`; `focused_force`/`fade_force`/`shadow_force` (D-Bus only).

## 5. Test tolerances and method (§7 of the spec)
- **The C oracle needs `libev` and `libconfig` installed.** Removing the C `jotacomp`
  package took both with it as orphans, after which `build/src/picom` fails with
  "libev.so.4: cannot open shared object file" — and `tests/xephyr.sh c` then runs the
  scenario with *no compositor at all*, silently producing screenshots that differ from
  jotacomp by exactly the effects (full opacity, square corners, no blur). Reinstall them
  (`pacman -S libev libconfig`) before trusting any `c` run. Until then, regressions can
  still be caught by diffing a new build against the last build verified against the C
  (`RUST_BIN=/usr/bin/jotacomp tests/xephyr.sh rust …`), which is how the GPU-recovery and
  signal work was checked.
- Oracle: `../build/src/picom --config ../picom.conf` (release build, `NDEBUG`), run through
  `tests/xephyr.sh c <scenario>`; Xephyr without glamor (`-glamor` produced GL framebuffer errors
  in the C build); Xvfb also works. Both report "Failed to enable vsync" (no swap control in a
  nested server) which is harmless.
- Screenshot comparison: `compare -metric AE -fuzz 2%` on steady-state frames; blurred areas
  `-fuzz 4%`.
- Animation traces: `--trace-frames` logs `TRACE t_ms wid x y w h opacity progress` per painted
  window per frame. The oracle is a *copy* of the C tree in the scratchpad with two env-guarded
  patches (`PICOM_TRACE` prints the same line at the end of `paint_all_new`;
  `PICOM_FAKE_VSYNC_US` sleeps in `glx_present`), never the repo source.
  **Both sides must run with the same frame pacing** (`--fake-vsync-us 16667` /
  `PICOM_FAKE_VSYNC_US=16667` in Xephyr, real vsync on the ThinkPad): the integrator uses the
  wall-clock frame interval, and in an unpaced nested server the C's frame times are erratic
  (blur on llvmpipe), which alone changes overshoot by 4× and close duration by 25 %.
  `tests/compare_trace.py` compares per segment: start/end rect (≤ 8 px), overshoot (≤ 4 px),
  visual settle time (≤ 60 ms), fade duration (≤ 30 ms). The duration until `progress == 1`
  is only loosely compared (≤ 40 %): after the geometry has settled the spring keeps stepping
  invisibly until the 1e-9 threshold, and that tail's length depends on step size (during it
  nothing is damaged, `paint_all_new` returns before `present`, so the loop spins unpaced in
  both implementations — a C quirk preserved as-is).

## 6. M1 decisions (GL stack)
- **Raw GLX FFI, not glutin.** glutin cannot wrap the Composite overlay window as its drawable
  without owning the connection, and it does not expose `glXBindTexImageEXT`. The hand-written
  binding in `src/ffi/mod.rs` is ~40 declarations; `glow` (0.16) provides the GL calls through
  `glXGetProcAddress`.
- **One connection**: `XOpenDisplay` → `XSetEventQueueOwner(XCBOwnsEventQueue)` →
  `XGetXCBConnection` → `x11rb::xcb_ffi::XCBConnection::from_raw_xcb_connection`. GLX uses the
  `Display*`, everything else uses x11rb. This is exactly the C's setup (`picom.c:1657`).
- **Xlib error handler is mandatory**: Xlib's default handler calls `exit()` on any async X
  error, including harmless ones GLX generates. `ffi::xerror` logs and continues, like the C's
  `xerror` (`picom.c:1031`).
- **GetGeometry round trip before `glXCreatePixmap`**, as the C does (`glx.c:389`): it is what
  makes the NameWindowPixmap visible to the GLX request stream and it reports the real size.
- The overlay's own `CreateNotify` is delivered to us (we select `SubstructureNotify` on root
  before `GetOverlayWindow`); it must be ignored, as `fill_win` does (`win.c:1739-1741`).
- Verified: Xephyr (llvmpipe) smoke scenario renders **pixel-identical** to the C oracle
  (`compare -metric AE -fuzz 2%` = 0); on the real server (Intel Iris Xe, Mesa 26.2) the spike
  composited the live i3 desktop with vsync enabled via `GLX_MESA_swap_control`.

## 7. Performance on the owner's ThinkPad (Intel Iris Xe, Mesa 26.2, 1920×1080, real vsync)

| metric | jotacomp | C picom (same session) |
|---|---|---|
| idle CPU (5 s, no damage) | 0 % (3 ticks) | 3 % (16 ticks) |
| RSS after start + one animation | 158 MB | 161 MB |
| frame interval while a zoom is moving | mean 16.6 ms, max 17 ms | (vsync) |
| CPU in the 5 s after an animation | 11 % (59 ticks) | 3 % (17 ticks) — see below |

The post-animation CPU is the spring's convergence tail: once the rounded geometry stops
changing, nothing is damaged, `paint_all` returns before `present`, and the loop spins until
`progress ≥ 0.999999999`. The C has the identical structure (`animation_timer` with timeout 0,
`picom.c:1493`), and under equal pacing in Xephyr both spin (see the "tail" measurement in
§8). It is a parity-preserved quirk; the fix (skip stepping when the rounded geometry is
stable, or sleep until the next vblank) is a one-line deviation the owner can request.
Tail measurement (Xephyr, llvmpipe, `--fake-vsync-us 16667` both, CPU ticks per second in
the window 0.9–1.9 s after a 400×300 window opens, then 3–4 s): C 203 / 0, jotacomp 279 / 0.

### Regression coverage of the historical fixes (spec §3/§7)
| commit | what must not regress | scenario |
|---|---|---|
| 893a4e8 | new windows are born with `animation_progress = 1` (no phantom mid-animation) | `scenario_anim.sh` open segment: start rect identical to the C |
| 9aa681a | `dwm_mask` cleared on every map (remap does not animate backwards) | `scenario_anim.sh` remap segment identical; `scenario_plain.sh` unmap/remap |
| d6197fa | `is_transient` short-circuit, `ANIM_NEXT_TAG` on same-geometry remap, dead PREV_TAG branches not ported | `scenario_anim.sh` remap (ANIM_NEXT_TAG no-op) and `--transient-for` windows in the soak |
| bb2b480 / 44cfa0b / 1c7466c / 36e6b73 | RandR monitor lookup (X-axis only, sticky index), monitor list refreshed | `scenario_hardening.sh` RandR mode change; zoom itself never uses the monitor centre |
| 893a4e8 (transient opening) | transient windows (dialogs, `WM_TRANSIENT_FOR`) open with the same zoom | `scenario_opacity.sh` dialog window, soak `--transient-for` |

## 8. Milestone status
| # | status |
|---|---|
| M0 | done: this file + `notes/` (commit `7ea1a72`) |
| M1 | done: `src/render/`, `src/ffi/`, `src/spike.rs` (`jotacomp --spike`) |
| M2 | done: `session.rs`/`events.rs`/`paint.rs`; `tests/scenario_plain*.sh` with `--no-effects` vs the C on `tests/plain.conf` are pixel-identical |
| M3 | done: rules unit tests; `tests/scenario_opacity.sh` (framed windows, focus moved via `_NET_ACTIVE_WINDOW`) gives the same opacities as the C in all three focus states (0.99 / 0.9 / code 0.9 & 0.8 / prop 0.5 / dock, dialog, slop 1.0 / leader group 1.0); C samples differ by +1..+3 only where blur bleeds from a neighbour |
| M4 | done: `tests/scenario_corners.sh` (rounded normal + override-redirect; rofi, dock, desktop excluded) is pixel-identical to the C |
| M5 | done: fade-in 0→0.9 traced at 14 steps/234 ms on both, fade-out identical per frame (`tests/scenario_anim.sh` + `tests/compare_trace.py`) |
| M6 | done: open zoom, remap (ANIM_NEXT_TAG no-op), resize+move spring (ANIM_IN_TAG) and close zoom match the traced C per frame under equal 60 Hz pacing; see "Animation trace method" below |

Test-environment quirks (XLibre server on this machine):
- A root property written by a client that disconnects immediately after flushing may never
  appear (the server drops the connection's unread data). `testclient --set-active WID 500`
  holds the connection for 500 ms; a real WM stays connected so this never affects production.
- `xprop -set` segfaults on this server; use `testclient --set-active`.
- The window manager is emulated by `testclient --framed`: a frame window on root with the
  client as a `WM_STATE`-bearing child, exactly what i3 presents to a compositor.
| M7 | done: `tests/scenario_unredir.sh` — identical redirect/unredirect sequence to the C (opaque fullscreen → unredirect; gone → redirect; `slop` fullscreen stays redirected; `_NET_WM_BYPASS_COMPOSITOR` below the top → unredirect); unredirected frames pixel-identical, redirected frames differ only where blur is missing |
| M8 | `tests/scenario_hardening.sh` (i3-restart reparent cycle, `_GTK_FRAME_EXTENTS` blur exclusion, client dying mid-animation, RandR mode change → root resize → backend rebuild) pixel-identical to the C; X server going away → clean exit; 2-hour soak (`tests/scenario_soak.sh`, Xephyr/llvmpipe, 14,074 churn iterations: framed/unframed/ARGB/override-redirect windows, unmap/remap, i3-style reparent cycles, clients dying mid-animation, fullscreen unredirect cycles, focus changes, dock windows, RandR mode changes): **alive at the end; RSS 223 MB after 30 s, max 265 MB, 260 MB at the end** (flat; llvmpipe keeps GL memory in-process). The C oracle under the same churn segfaulted after 326 iterations (deviation 10). Debug build (overflow checks, debug asserts) runs the hardening, animation and plain scenarios without panics |
| M9 | done: `src/render/blur.rs` (dual-Kawase, 5 iterations, offset 4.5, corner mask on the final pass, `blur_opacity` from the fade state). Opacity, overlapping-window and unredirect scenarios are pixel-identical to the C with every effect on |
| M10 | `pkg/PKGBUILD` (builds from the checkout, runs the unit tests in `check()`), `pkg/jotacomp.desktop` autostart entry, `README.md` with the differences; `makepkg -f` produced `jotacomp-0.1.0-1-x86_64.pkg.tar.zst` |

## 9. Licensing
The rewrite is a port of the C tree and inherits its licenses per file (`NOTICE`, SPDX headers
in every Rust source file). `Cargo.toml` and the PKGBUILD declare `MIT AND MPL-2.0`; the
earlier `MPL-2.0` declaration had no basis. Open items for the owner: confirm the copyright
line and the license of the original files; confirm the provenance and license of the fork's
animation code; decide whether `notes/`, which quotes C source, should be published.
