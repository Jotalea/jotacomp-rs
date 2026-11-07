# Performance audit: why jotacomp drops frames under load

## Status (branch `perf`)

| item | state | commit |
|---|---|---|
| 0 measure | done: `--perf` / `JOTACOMP_PERF=1`, GPU timer query | fence/perf |
| 1.1 opacity 0.99 → solid, unredirect | done (`OPACITY_SOLID_THRESHOLD`) | opacity |
| 1.2 local blur damage expansion | done, per blurred window | paint |
| 1.3 skip invisible blur / iterations per profile | done (opacity 0 skipped; `BLUR_ITERATIONS_COMPAT`) | paint, region |
| 1.4 clip to `reg_visible` | done | paint |
| 1.5 specialised window shader | done (interior program; rim keeps the full shader) | render |
| 1.6 masks only for shaped windows; no per-frame grab | done (blur cache replaces the mask for rounding) | paint, x |
| 1.7 present copy | not done | — |
| — paint only the current damage (found later: without buffer age the C repainted everything) | done, with the per-window blur cache | paint |
| 2.1 fence instead of `glFinish` | done | render |
| 2.2 EGL high-priority context (+ GLES 2) | not done | — |
| 2.3 scheduling priority | done (`SCHED_RR` → `nice -10` → log) | x |
| 2.4 vblank-relative pacing | partly: no frame for bare `PropertyNotify`; no pacing | region |
| 3.1 batched damage fetches, skip unpainted windows | done | x |
| 3.2 no grab for irrelevant properties; cached props; `find_toplevel` map | done | x |
| 3.3 region algorithm | done (band merge, O(n+m)) | region |
| 3.4 `glGetError` only on request, `STREAM_DRAW` | done; binding churn not touched | fence/perf |

Every change is a separate commit, verified pixel-identical to the previous build with
`tests/perf-scene.sh` on Xephyr. Numbers from the user's real GPU (buffer age, vsync) are still
needed: Xephyr/llvmpipe has no buffer age, so it cannot show the steady-state gain.

Audited on `gl21-compat` @ `e16dc5e`. Reference machine: Intel Iris Xe (TGL GT2, Mesa iris), 8 threads,
one 1920×1080@60 panel. The iGPU **shares both GPU time and memory bandwidth** with the game, OBS,
the browser and the CPU. Each full-screen pass the compositor makes is bandwidth taken from all of them.

Symptom: with a game, OBS or heavy CPU load running, the composited screen looks like ~20 FPS. The game
itself renders at 60+ and OBS's recording (which captures the game window, not the compositor output)
stays smooth.

The cause is several problems stacking up. Every frame does far more GPU work than it needs to (§1).
That work waits in the same GPU queue as the game, and the main thread then blocks on it with
`glFinish` (§2). Meanwhile the event loop does synchronous X round trips, some of them while holding a
server grab, so a starved CPU or X server delays every frame further (§3).

Most of these behaviours are faithful ports of picom. `NOTES.md` treats the C code as the
contract, so every fix below is a **deliberate deviation** and needs an entry there.

Legend: **Impact** is the expected gain on this machine. **Effort** is S/M/L. Items are in the
order I'd tackle them.

---

## 0. Measure first (S)

Nothing in the code measures frame cost today. Add this before changing anything, so each fix can
be checked:

- CPU timings per `draw_callback`: `handle_pending_updates`, `paint_preprocess`, `paint_all`
  (submit), `present` (swap + finish). Log a rolling p50/p99 at `debug` level.
- GPU time per frame with `GL_ARB_timer_query` (`GL_TIME_ELAPSED`, double-buffered queries so
  they never stall). This is core in 3.3 and an extension on Mali/lima, so make it optional there.
- A count of X round trips per frame. Wrap `.reply()` call sites in a counter.

---

## 1. GPU work per frame

### 1.1 `active-opacity = 0.99` makes every window translucent. **Impact: very high.** (S)

`src/config.rs:68`, `src/win.rs:332` (`calc_mode`)

The focused window gets opacity 0.99 and every other window gets 0.9. `calc_mode` returns
`WinMode::Trans` for anything below 1.0, so **no window is ever `Solid`**. That has three effects:

1. **Unredirection never happens.** `unredir-if-possible` needs the topmost window to be `Solid`
   and fullscreen (`paint.rs:559`). A focused fullscreen game is 0.99, so it stays composited
   forever instead of bypassing the compositor completely.
2. **Every window gets the full dual-Kawase blur behind it**, including a fullscreen game where
   the blur contributes only 1% of the final pixel (see 1.3).
3. **Occlusion culling cannot work.** `reg_ignore` only accumulates non-`Trans` windows
   (`paint.rs:551`), so it is always empty. Everything is drawn back to front with blending.

For a focused fullscreen game, that means roughly 5–6 full-screen read+write passes every frame:
wallpaper, the blur downsample from full resolution, the blur upsample to full resolution, the
blended game, and the present copy. With 1.0 the cost would be **zero** (unredirected).

Fix options, from least to most behaviour change:
- Add a rule that forces opacity 100 for fullscreen windows. This is the `fullscreen` c2 target
  (picom has it), and it also restores unredirection.
- Treat `opacity ≥ 0.99` as `Solid` for mode, blur and unredirect purposes while still drawing
  it at 0.99.
- Set `ACTIVE_OPACITY = 1.0`. A 1% difference is not visible.

### 1.2 Blur inflates the damage to the whole screen on every frame. **Impact: very high.** (M)

`src/paint.rs:398-400`

```rust
let resize_factor = t.map(|k| self.mwr(k).stacking_rank).unwrap_or(1).max(1);
reg_damage = reg_damage.resized(bw * resize_factor, ...);   // bw = 321
reg_paint  = reg_damage.resized(bw * resize_factor, ...);   // again
```

`t` is the bottom-most painted window, so `stacking_rank = (painted windows − 1)`. With just a bar,
a browser and a terminal, the damage grows by 642 px on each side, and then again for `reg_paint`.
**Any damage at all (a blinking cursor, a clock tick, a spinner in a browser tab) becomes a
full-screen repaint** with full-screen blur passes. `use-damage` and buffer age are effectively
off.

Fix: only expand where a blurred window can actually see the damage. Walk the paint list from the
top. For each blurred `Trans` window `w` whose bound intersects the current damage, union in
`resize(damage ∩ bound(w), expand) ∩ bound(w)`. The expansion is then local and grows only once per
overlapping blur layer, not once per window in the stack. (Newer picom versions dropped this
multiplier for the same reason.)

### 1.3 Blur runs behind windows where it cannot be seen. **Impact: high.** (S–M)

`src/paint.rs:542` (`blur_window`), `src/render/blur.rs:257`

- Five down passes and five up passes, each over the window bound ∩ paint region expanded by
  321 px. The first downsample reads the full-resolution back texture. The last upsample writes
  full resolution with blending.
- The blur's visible weight is `(1 − window alpha)`. For a 0.99 window that is 1%. For an opaque
  window with an ARGB visual (the content alpha is 1 almost everywhere) it is close to zero.
  - Skip the blur when `opacity ≥ ~0.97` and the visual has no alpha.
- The blur is not clipped by the windows above it. Once 1.1 lets windows be `Solid`, intersect
  `reg_blur` with the region that is not covered by `reg_ignore` (see 1.4).
- Strength 16 (5 iterations) is expensive for an iGPU and far beyond what Mali-400 can do. Make the
  iteration count depend on the profile, for example 5 on Core33 and 2–3 or off on Compat21.

### 1.4 `reg_visible` is computed and thrown away, so occluded areas are overdrawn. **Impact: high once 1.1 is fixed.** (S)

`src/paint.rs:435`, `src/paint.rs:439`

```rust
let _ = &reg_visible_w;
...
let _ = reg_visible;
```

The wallpaper is composed over all of `reg_paint`, even under opaque windows. Every window is
composed over all of `reg_paint_in_bound`, even where opaque windows above cover it. Picom's GL
`compose` also ignores `reg_visible` (that's where this came from), but clipping to it is safe:

- `reg_ignore` is built from non-`Trans` windows *without corners*, so rounded corners stay correct.
- A blur on a higher window samples the back buffer after the opaque windows have been drawn. A
  pixel that a lower window never wrote would have been overwritten by the opaque window anyway.

Fix: `compose(root, …, &reg_paint.intersect(&reg_visible))`, and `reg_paint_in_bound ∩
reg_visible_w` for each window. With a maximised `Solid` window this removes the wallpaper pass and
every window beneath it.

### 1.5 The window shader does work that this configuration never needs. **Impact: medium (high on Mali).** (M)

`src/render/shaders.rs:79-118` and the Compat21 equivalents

Each fragment:
- samples `tex` at `(0, 0.5)` for the border colour, a filtered `texture()` call on every pixel;
- `texelFetch`es the `brightness` texture, although `max_brightness` is always 1.0 here, so the
  branch is dead;
- applies `dim` (always 0) and `invert_color` (always false);
- evaluates the rounded-rect SDF for every pixel, including the large interior where it can never
  matter;
- samples the mask texture (see 1.6).

Fix:
- Compile a specialised program with the dead features removed (`#define`s).
- Draw rounded windows as an interior rectangle with a trivial `texelFetch × opacity` shader plus
  four corner quads and edge strips with the full shader.
- For `corner_radius == 0` with no mask, use the trivial shader everywhere.

On fill-rate-bound GPUs (Mali-400/450, GMA) this is the largest per-pixel cost after the blur.

### 1.6 Mask textures are used where a uniform would do, and rebuilt on every animation frame. **Impact: medium.** (S–M)

`src/paint.rs:544-567`, `src/render/blur.rs:210` (`make_mask`), `src/paint.rs:707-712`

- With corner radius 16, every window gets a full `widthb × heightb` mask texture: R8 on Core33,
  **RGBA8 on Compat21**, which is 8 MB per 1080p window, a lot on a 1 GB Mali board. For an unshaped
  window this texture is all white. The corner rounding is done by the SDF and only needs the
  size. Pass the size as a uniform (Compat21 already does, as `mask_size`) and skip the texture
  unless `bounding_shaped`.
- `need_mask` is evaluated before the `Trans` check, so masks are built even for windows that
  never blur.
- During a zoom animation the size changes every frame. `animation_step` → `win_on_win_size_change`
  → `win_release_mask`, then `blur_window` → `make_mask`. That's **a texture allocation, an FBO
  create/delete, a clear and a fill per animating window per frame.** It also sets
  `pending_updates = true` (`session.rs:1189`), so every animation frame takes a server grab (see
  3.2).

### 1.7 The present copy and the offscreen back buffer. **Impact: low–medium.** (L)

`src/render/mod.rs:1020`

Everything is drawn into `back_texture`, then `present` copies `reg_damage` to the window back
buffer. That's one more full-screen read+write when the damage covers the whole screen. It's
needed because the blur samples the back buffer. Two ways to avoid it:
- on frames where no blurred window intersects the damage, render straight into the default
  framebuffer;
- only `glCopyTexSubImage2D` the regions the blur actually reads.

Leave this until 1.1–1.4 are done.

---

## 2. GPU contention and frame pacing

### 2.1 `glFinish()` after every swap blocks the main thread on the shared GPU queue. **Impact: very high under load.** (M)

`src/render/mod.rs:1065-1068`

```rust
ffi::glXSwapBuffers(...);
if !self.is_nvidia { self.gl.finish(); }
```

When the GPU is busy with the game and OBS, the compositor's commands queue behind theirs.
`glFinish` then blocks the *whole* event loop until they complete. No X events are read, no damage
is collected, and the next frame cannot be prepared. A missed vblank becomes a frame at 30, then
20 FPS. This matches the reported symptom closely.

Fix: replace it with a fence.
- After the swap, `glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE)`.
- Before *starting* the next frame, `glClientWaitSync` with a short timeout. Alternatively, keep
  handling events and only skip rendering while the previous fence is unsignalled.
- This keeps picom's intent (never queue more than one frame) without blocking event handling.
- Fences are core in 3.2 and available through `GL_ARB_sync` on most 2.1 drivers. Keep `glFinish`
  as the fallback when neither is available.

### 2.2 No GPU priority for the compositor. **Impact: high under GPU load.** (L)

The context is a plain GLX context, so the kernel schedules it at the same priority as the game.
GLX has no context-priority attribute, but EGL does: `EGL_IMG_context_priority`, which Mesa
supports on iris, radeonsi, freedreno and others. KWin and Mutter use it for exactly this case.

- Moving to EGL on X11 (`EGL_KHR_platform_x11` + `EGL_KHR_image_pixmap` instead of
  `GLX_EXT_texture_from_pixmap`) unlocks `EGL_CONTEXT_PRIORITY_HIGH_IMG`.
- On i915 a priority above normal needs `CAP_SYS_NICE`. Query `EGL_CONTEXT_PRIORITY_LEVEL_IMG`
  after creation and log what you actually got.
- It also gives a native GLES 2 path, which is lima's best-supported API on Mali-400/450, and a
  cleaner route than desktop GL 2.1 for the "GLES support" goal.

### 2.3 No CPU scheduling priority. **Impact: high under CPU load.** (S)

The compositor runs at normal priority, so under heavy CPU load it competes with the game, OBS's
encoder and browser renderers for time. Request `SCHED_RR` through rtkit
(`org.freedesktop.RealtimeKit1.MakeThreadRealtime`) or `setpriority(-n)` when permitted, with
`SCHED_RESET_ON_FORK`. Picom does this too. Fall back silently.

### 2.4 Frames start as soon as an event arrives, not just before vblank. **Impact: medium.** (M–L)

`src/main.rs:72-140`

Every X event sets `redraw_needed` (`events.rs:30`, unconditionally, including title changes). The
loop then renders immediately and blocks in swap/finish. A frame started early in the vblank
interval misses game frames that arrive a few ms later, so they wait a full extra refresh. That
shows up as judder even when the average rate is fine.

Fix:
- Pace on Present `CompleteNotify` or `GLX_OML_sync_control` MSC/UST.
- Render once per refresh, starting about `last_frame_cost + margin` before the next vblank.
  Picom v10+ does this.
- Only queue a redraw for events that can change pixels: damage, map/unmap, configure, shape, and
  the opacity/state properties.

---

## 3. CPU and X round trips (makes everything worse when the CPU or X server is busy)

### 3.1 One synchronous `XFixesFetchRegion` round trip per DamageNotify. **Impact: high.** (M)

`src/events.rs:262-293` (`repair_win`)

Every damage event does `damage_subtract` and then a blocking `xfixes_fetch_region(...).reply()`.
The game, OBS's preview, video in the browser and animated tabs all damage continuously, so that's
one round trip per window per frame or more. **This includes windows on hidden tags, which are
moved off-screen and never painted.** When the X server is CPU-starved, every round trip can cost
milliseconds.

Fix, combining any of the following:
- Pipeline the requests: collect the damaged windows while draining the queue, send every
  subtract and fetch, then read all the replies.
- Skip the fetch for windows that are not `to_paint` or are fully off-screen. Use
  `damage_subtract(dmg, NONE, NONE)` and drop the damage.
- Use `ReportLevel::BOUNDING_BOX` for windows that usually damage most of their area (games,
  video). The event carries the area, so no fetch is needed.

### 3.2 Any property change on any window grabs the X server. **Impact: high.** (M)

`src/events.rs:211`, `src/session.rs:1790` (`handle_pending_updates`), `src/session.rs:1128` (`win_on_factor_change`)

`ev_property_notify` sets `pending_updates = true` for every non-root PropertyNotify. Browsers
update `_NET_WM_NAME` and `_NET_WM_USER_TIME` on every tab-title change and every input event.
`handle_pending_updates` then:
- `grab_server().check()`, a round trip. **While the grab is held, the game's and OBS's X
  requests are blocked**;
- `get_input_focus()`, another round trip, every time;
- for every window with `FACTOR_CHANGED` (also set by every ConfigureNotify move or resize), runs
  `win_on_factor_change`. That does `refresh_state_props` (2 `get_property` round trips), the
  `_GTK_FRAME_EXTENTS` existence check in `blur_background_exclude` (1 round trip per call through
  `match_list`), and more. `group_on_factor_change` repeats this for every window in the leader
  group;
- `ungrab_server().check()`, another round trip.

Fix:
- Only set `pending_updates` for atoms that are actually tracked. `_NET_WM_USER_TIME` and the
  names should not force a grab unless a rule uses `name`; this config does use it, for `slop`
  only.
- Cache `_NET_WM_STATE`, `_NET_WM_BYPASS_COMPOSITOR` and `_GTK_FRAME_EXTENTS` per window, and
  refresh the cache only on the matching PropertyNotify (which is already received, since they
  are in `tracked_atoms`).
- Send property requests in batches and collect the replies together instead of one blocking
  `reply()` at a time.
- Drop the `.check()` on grab/ungrab, or at least on ungrab.

### 3.3 `Region` operations are O(n³), and building a region rect by rect is O(n⁴). **Impact: medium (spiky).** (M)

`src/region.rs:124` (`combine`), `src/region.rs:213` (`union_rect`), `src/region.rs:235` (`resized`)

`combine` loops over every y band × every x boundary × every rect (`any(...)` twice per cell).
`union_rect` rebuilds the whole region for each rectangle, and `from_rects`, `resized`, and the
damage loop in `repair_win` all call it in a loop. A browser damage report with a few hundred
rectangles (scrolling, many small repaints) costs real milliseconds on the main thread, and that
happens on every damage event.

Fix:
- Sort the rectangles once and do a single sweep over all inputs (or use a proper banded pixman
  algorithm).
- Alternatively, link `pixman-1`, which the system already has and which is what the C used.
- Also clamp pathological damage. If a fetched region has more than N rects, use its extents.

### 3.4 Smaller CPU costs per frame. **Impact: low.** (S)

- `check_err` → `glGetError` after every `compose`, `fill` and `blur` (`render/mod.rs:969` and
  others). It is cheap on plain Mesa, but it forces a sync with `mesa_glthread` or NVIDIA threaded
  optimisations. Run it only in debug builds or behind a flag.
- `upload_i32`/`upload_u32` re-specify buffer storage with `STATIC_DRAW` for every draw
  (`render/mod.rs:845-859`). `blur` allocates two new `Vec<u8>` per call plus `coord_r`/`indices_r`
  (`blur.rs:303-316`). Use `STREAM_DRAW`, reuse the scratch buffers, and upload all of a frame's
  geometry into a single buffer.
- Each `compose` binds and unbinds the program, three texture units, the FBO, `draw_buffer(BACK)`
  and the vertex state. Bind the FBO and program once per frame and skip redundant bindings.
- `paint_preprocess` collects the stack into a new `Vec` twice per frame. `paint_all` clones
  `screen_reg` per window and computes unused regions (`paint.rs:429-435`).
- `find_toplevel` is a linear scan over all windows and runs on every PropertyNotify
  (`session.rs:345`). Keep a `client → frame` map.
- The DPMS check is a round trip every 0.5 s. That's negligible, but it could be event-driven.

---

## 4. Specific to weak hardware (Mali-400/450, GMA, R300)

These follow from the items above but weigh much more on fill-rate-limited hardware:
- **Blur is the main problem.** Default to 0–2 iterations on `Compat21`, or disable it there (1.3).
- Compat21 masks are RGBA8. With 1.6, unshaped windows need no mask at all.
- Specialised shaders (1.5): Mali-400's fragment processor has no dynamic-branch shortcut worth
  relying on, so the dead uniforms still cost ALU cycles. Use `mediump`-safe pixel maths. Pixel
  coordinates above 2048 lose precision in fp16, which matters if a GLES path is added.
- `glFinish` (2.1) hurts most on the slowest GPUs.
- GLES 2 through EGL (2.2) is lima's main API and likely the more robust path.

---

## Suggested order

| # | Item | Effort | Expected effect on the reported scenario |
|---|------|--------|----------------------------------------------|
| 1 | 1.1 opacity 0.99 → Solid/unredirect for fullscreen | S | fullscreen game bypasses the compositor entirely |
| 2 | 2.1 replace `glFinish` with a fence | M | event loop stops stalling behind the game's GPU work |
| 3 | 1.2 local blur damage expansion | M | small damages stop being full-screen repaints |
| 4 | 3.2 no server grab for irrelevant property changes; cache props | M | game/OBS no longer blocked by grabs |
| 5 | 3.1 batch/skip damage fetches | M | fewer round trips per frame |
| 6 | 1.4 clip to `reg_visible` + 1.3 skip invisible blur | S–M | large overdraw/bandwidth cut once windows can be Solid |
| 7 | 2.3 RT/nice scheduling | S | survives CPU-heavy load |
| 8 | 1.6 masks → uniforms, no per-frame rebuild | S–M | smoother open/close animations |
| 9 | 1.5 specialised window shader | M | big win on Mali/GMA, moderate on Xe |
| 10 | 3.3 region algorithm | M | removes CPU spikes with busy browsers |
| 11 | 2.4 vblank-relative pacing | M–L | lower latency, less judder |
| 12 | 2.2 EGL + high-priority context (+ GLES2) | L | compositor preempts the game on the GPU |
| 13 | 1.7, 3.4 | S–L | polish |

## Environment notes (not code)

- If OBS uses **Screen Capture (XSHM)**, each captured frame reads the composited screen back into
  CPU memory, which can stall the GPU pipeline. **Window Capture (Xcomposite)** of the game, or
  PipeWire where available, is much cheaper.
- On an iGPU, browser hardware video decoding and OBS's encoder (QSV/VAAPI) share the same GPU.
  Those settings move load as well.
