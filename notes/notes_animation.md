# Animation and fade stepping (verified against the C)

All line numbers refer to the `jota` branch at commit `8abeacf`.

## 0. Build facts that change semantics

- The PKGBUILD builds with `--buildtype=release` (`pkg/PKGBUILD:35`) and `meson.build:20-21`
  adds `-DNDEBUG` for release builds. **Every `assert()` in the C is compiled out.**
  Several asserts are violated on the normal animation path (see §5, §6); the rewrite must
  reproduce the *non-asserting* behaviour, never abort.
- `animation-delta` is **not** read anywhere in `src/` (`grep animation_delta src/` is empty).
  It is dead config. Animation stepping uses wall-clock frame deltas (§3).

## 1. Options that reach the animation/fade code

| option | value in `picom.conf` | C default (`src/config.c`) | used at |
|---|---|---|---|
| fading | true | – | `set_default_winopts` → `wintype_option[*].fade = fading_enable` (`config.c:411-413`) |
| fade-in-step | 0.04 | 0.028 (`config.c:502`) | `picom.c:234` |
| fade-out-step | 0.04 | 0.03 (`config.c:503`) | `picom.c:237` |
| fade-delta | 10 ms | 10 (`config.c:504`) | `picom.c:595,601`, `fade_timeout` `picom.c:192` |
| animations | true | false (`config.c:507`) | `picom.c:616`, `win.c:1101`, `win.c:2515` |
| animation-stiffness | 350 | 200 (`config.c:513`) | `picom.c:627` |
| animation-dampening | 18 | 25 (`config.c:516`) | `picom.c:638` |
| animation-window-mass | 1.0 | 1.0 (`config.c:515`) | `picom.c:639` |
| animation-clamping | false | true (`config.c:517`) | `picom.c:675` |
| animation-for-open-window | zoom | none (`config.c:508`) | `win.c:499` |
| animation-for-unmap-window | zoom | none (`config.c:510`) | `win.c:515`, `win.c:2515` |
| animation-for-transient-window | zoom | none (`config.c:509`) | `win.c:505` |
| animation-for-next-tag / prev-tag | unset → none (`config.c:511-512`) | | `win.c:508` (reachable! see §4.3) |
| animation-stiffness-tag-change | unset → 200 (`config.c:514`) | | `picom.c:630` (reachable via §4.3) |
| enable-fading-next-tag | unset → default false (verify in `config.c`) | | `win.c:510` |
| animation-exclude | Polybar, slop | | `win.c:1108` `win_should_animate` |
| `wintype_option[t].animation` | unset for every type → `OPEN_WINDOW_ANIMATION_INVALID` (`config.c:437-439`) | | `picom.c:618`, `win.c:494`, `win.c:1104`, `win.c:2515` |
| `wintype_option[t].fade` | = `fading` = true for every type | | `win.c:1094` |

Enum values (`src/config.h:43-58`): NONE=0, FLYIN=1, SLIDE_UP..SLIDE_OUT_CENTER=2..9, ZOOM=10,
MINIMIZE=11, SQUEEZE=12, SQUEEZE_BOTTOM=13, INVALID=14.
Because every per-wintype `animation` is INVALID (14, non-zero), the checks
`wintype_option[t].animation != 0` (`picom.c:618`, `win.c:1104`, `win.c:2515`) are always true and
`wintype_option[t].animation != INVALID` (`win.c:494`) is always false. Net: the global
`animation-for-*` options always apply; window type never disables animation.

## 2. Fade stepping (`src/picom.c`)

`paint_preprocess` (`picom.c:582`) computes integer fade steps once per frame:

```
now = get_time_ms()                      // CLOCK_MONOTONIC ms, picom.c:112
if ps.fade_time != 0: steps = (now - fade_time) / fade_delta   // integer division
else:                  fade_time = now; steps = 0
fade_time += steps * fade_delta          // picom.c:593-601
```

`run_fade` (`picom.c:210-246`), per window:
1. If state is MAPPED or UNMAPPED → not fading, return false.
2. If `!win_should_fade(w)` (`win.c:1085`: `fade_force` unset → `fade_excluded` → `wintype.fade`)
   → `opacity = opacity_target` (instant).
3. If `opacity == opacity_target` → return false (finished).
4. If `steps > 0`: opacity moves toward target by `fade_in_step*steps` (clamped to
   `[0, target]`) or `fade_out_step*steps` (clamped to `[target, 1]`).
5. Return **true** even if the target was just reached (so one more frame runs to finish the
   state transition).

`fade_running` = any window returned true. After the loop, `win_check_fade_finished`
(`win.c:2553`) is called for every window: when `opacity == opacity_target`,
UNMAPPING → `unmap_win_finish`, DESTROYING → `destroy_win_finish` (frees), MAPPING →
`map_win_finish` (state MAPPED, `in_openclose=false`), FADING → MAPPED.

Fade timer (`picom.c:1484-1489`): one-shot libev timer armed with `fade_timeout` =
`clamp(fade_delta + fade_time - now, 0, 2*fade_delta)` ms, only when `fade_running` and not
already armed; its callback just `queue_redraw`s. When `!fade_running`, `ps.fade_time = 0`
(`picom.c:1511-1513`). Steady-state fade therefore ticks every ~10 ms, each tick advancing
opacity by 0.04 → a 0→1 fade takes 25 ticks ≈ 250 ms; 0→0.99 also 25 ticks (last one clamps).
Fade is independent of vsync (the fade timer fires between frames); the animation timer, if
also active, forces a redraw every frame anyway.

First-frame rule (`picom.c:1448-1460`): while `ps.first_frame`, all windows have their fading
skipped (`win_skip_fading`) before `paint_preprocess`.

## 3. Animation stepping (`src/picom.c:603-606, 616-779, 810-811, 1491-1496, 1514-1516`)

Timing:
```
if animations && ps.animation_time == 0: ps.animation_time = now
delta_secs = (now - ps.animation_time) / 1000.0        // picom.c:603-606
... per-window step using delta_secs ...
if (animation_running) ps.animation_time = now         // picom.c:810 — NOTE: tests the POINTER,
                                                       // always true → animation_time = now
                                                       // on every paint_preprocess
draw_callback_impl: if !animation_running: ps.animation_time = 0   // picom.c:1514
```
Consequences: the first step of any animation uses `delta_secs = 0` (position unchanged, only
`progress` recomputed); subsequent steps use the real wall-clock time since the previous
`paint_preprocess`. The animation timer (`picom.c:1493-1495`) is armed with a 0 s timeout when
`animation_running`, i.e. a redraw is queued immediately; frame pacing then comes from the
backend's `present` (vsync). **The ODE is integrated with variable `dt` = frame interval.**

Per-window step runs iff (`picom.c:616-619`):
- `o.animations`
- `!isnan(progress) && progress <= 0.999999999`
- `wintype.animation != 0` (always true, §1)
- `win_is_mapped_in_x(w)` (`win.c:2987`): state ∈ {MAPPING, FADING, MAPPED, DESTROYING} or
  flag `WIN_FLAGS_MAPPED`. **UNMAPPING is excluded.** So a window that is merely unmapped
  (e.g. i3 workspace switch) does *not* step its zoom-out; it only fades out (§6). A window
  that is unmapped *and then destroyed* (normal close: X sends UnmapNotify then DestroyNotify)
  becomes DESTROYING and does zoom out. Verified by reading `win_is_mapped_in_x`; this code is
  from the upstream sync commit `70c729d`, not a local fix.

Step math (`picom.c:621-697`), with `k = animation_stiffness` (350 unless tag flags, §4.3),
`c = animation_dampening` (18), `m = animation_window_mass` (1):
```
for q in {center_x, center_y, w, h}:
    a_q = (k * (dest_q - q) - c * v_q) / m
    v_q += a_q * dt
    q_new = q + v_q * dt
if w_new < 0: w_new = 0 ; if h_new < 0: h_new = 0          // picom.c:669-673 (velocity NOT reset)
clamping=false → q = q_new (overshoot allowed)             // picom.c:692-697
```
Note the order: `w->opacity_target = win_calc_opacity_target()` is recomputed at `picom.c:634-635`
when `state == FADING` (and not ANIM_FADE) *inside* the animation step.

Geometry submission (`picom.c:702-736`):
```
new_x = round(center_x - w*0.5); new_y = round(center_y - h*0.5)
new_w = round(w); new_h = round(h)
position_changed = new_x != g.x || new_y != g.y ; size_changed = new_w != g.width || new_h != g.height
if was_painted && geometry_changed: add_damage_from_win(w)   // old extents (uses old g/widthb)
progress = 1 - inv_og_distance * sqrt(dx²+dy²+dw²+dh²)        // dist to dest, all four components
if progress < old_progress: progress = old_progress           // monotone non-decreasing
g.x,g.y,g.width,g.height = new_*  (int16/uint16 casts)
```
`picom.c:738-748` (tag logic) is unreachable in this config unless `animation_is_tag > ANIM_IN_TAG`,
which needs the §4.3 path; document but treat as a no-op except in that path.

```
if size_changed:
    win_on_win_size_change(w)           // win.c:1385: widthb/heightb = g.w/h + 2*border;
                                        // sets IMAGES_STALE, releases mask, pending_updates=true
    bounding_shape = rect(0,0,widthb,heightb)   // picom.c:754-757: shaped windows become rects
    win_clear_flags(w, PIXMAP_STALE)    // pixmap is NOT refetched during animation
    win_process_image_flags(w)          // only SHADOW_STALE remains → no-op with shadow=false
if was_painted && geometry_changed: add_damage_from_win(w); reg_ignore_valid = false   // new extents
if progress >= 0.999999999:
    progress = 1; all velocities = 0
    opacity = win_calc_opacity_target(w)   // picom.c:776 — snaps opacity (skips remaining fade)
animation_running = true
```
`win_on_win_size_change` asserts state ∉ {UNMAPPED, DESTROYING, UNMAPPING} (`win.c:1395`) but is
called for DESTROYING windows during zoom-out; harmless because NDEBUG.

Termination: only when the 4-D distance to destination ≤ 1e-9 × original distance. With the
spring underdamped (ζ = 18 / (2·√350) ≈ 0.48) and no clamping:
- Zoom **open** (0×0 → W×H, centre fixed): ~18 % size overshoot, visible motion settles in
  ≈0.5 s, but `progress` only crosses 0.999999999 after ≈2.3 s (exp decay rate ζω = 9/s). During
  that tail, `is_animating` (`backend.c:414`) stays true, so the animated paint path is used,
  but no damage is added because the rounded geometry no longer changes. The rewrite must keep
  the same termination rule (it affects when opacity is snapped and when the paint path
  switches).
- Zoom **close** (W×H → 0×0): `w`/`h` are clamped at 0 on the first overshoot crossing
  (≈126 ms after start) which makes dist = 0 → progress = 1 immediately → opacity snapped to
  target (0) → `win_check_fade_finished` destroys the window the same frame. So a close is
  ≈126 ms of shrinking (fade-out runs concurrently but is cut short).

## 4. Animation initialisation

### 4.1 Map (`win.c:636-747` `win_process_update_flags`, called from `refresh_windows` inside the
grabbed critical section)
Preconditions: window has SIZE_STALE|POSITION_STALE (always true for new windows, `win.c:1839`,
and for re-mapped windows, `win.c:2251-2252`), `win_should_animate` (`win.c:1100`: animations on,
wintype animation ≠ 0, not matching `animation-exclude`).
```
was_visible = win_is_real_visible(w) before MAPPED flag processed (false for a fresh map)
if was_visible: add_damage_from_win(w)
win_update_bounding_shape(w)            // also calls win_on_factor_change → focus/opacity rules
if !was_visible && g == pending_g (all four fields): dwm_mask |= ANIM_NEXT_TAG   // §4.3
if !was_visible || dwm_mask:
    init_animation(w)                   // §4.2, sets animation_center_x/y, animation_w/h
    dest_center = pending centre; dest_w/h = pending size
    g = rect from animation_center/size (rounded)          // win.c:693-698
else:                                   // configure while mapped: animate move/resize
    animation_is_tag = ANIM_IN_TAG; dest_* = pending_g centre/size   // start = current animation_*
dwm_mask = 0; g.border_width = pending border
inv_og_distance = 1/sqrt(sum of squared component distances); inf → 0
if reg_ignore_valid: release old_win_image; old_win_image = clone(win_image, bounding_shape) if win_image
progress = 0.0
```
Then `SIZE_STALE` → `win_on_win_size_change` + `win_update_bounding_shape` again, damage;
`POSITION_STALE` cleared; `win_update_monitor`.
Not animated (`win_should_animate` false) → `g = pending_g` (`win.c:746`).

Note `g` of a brand-new window is all zeros (`fill_win` never sets `g`; `win.c:1647-1731`,
`1796`) while `pending_g` is the real geometry, so the `g == pending_g` test is false for
first maps unless the window is literally 0×0 at 0,0.

The mapped-window move/resize path (`ANIM_IN_TAG`) is reachable with this config: any
ConfigureNotify on a visible window (i3 re-tiling, floating move) starts a spring animation from
the current `animation_*` values to the new geometry (this is what makes i3 layout changes glide).
`ANIM_IN_TAG` stiffness stays 350 (`picom.c:628` skips the tag stiffness when ANIM_IN_TAG set).

### 4.2 `init_animation` (`win.c:477-633`) for this config
```
CLEAR animation_is_tag
monitor centre: if randr_monitor == -1: win_update_monitor(); if still -1 → root centre
               else centre of ps.randr_monitor_regs[randr_monitor]  (only used by FLYIN/MINIMIZE/… ;
               ZOOM does not use it)
animation = animation_for_open_window (zoom)      // wintype animation is INVALID → skipped
if is_transient(w): animation = animation_for_transient_window (zoom)
else if dwm_mask & ANIM_NEXT_TAG: animation = animation_for_next_tag (none); animation_is_tag |= ANIM_SLOW
        (NONE < ZOOM); if enable_fading_next_tag: opacity=0, state=FADING
else if dwm_mask & ANIM_UNMAP: animation = animation_for_unmap_window (zoom)
targets: normally (animation_center_x, center_y, w, h); if ANIM_UNMAP: (dest_center_x, dest_center_y, dest_w, dest_h)
ZOOM: target centre = pending_g centre (or g centre if ANIM_SPECIAL_MINIMIZE, unreachable here);
      target w = target h = 0
NONE: animation_center = pending centre, animation_w/h = pending size (note: writes the
      non-dest fields regardless of ANIM_UNMAP)
```
`is_transient` (`win.c:180-186`): `window_type != NORMAL` **or** (`window_type != TOOLTIP` and
client window has `WM_TRANSIENT_FOR`). With both transient and open animations = zoom this
distinction has no visible effect; still port it (cheap) so the config constants remain
independent.

### 4.3 Re-map at identical geometry (`ANIM_NEXT_TAG` path)
If a window is unmapped without its zoom-out running to completion (e.g. `win_skip_fading` because
the screen was unredirected or the window was never damaged, `win.c:2539-2545`), `g` keeps the
old full geometry; if it is re-mapped at the same geometry, `g == pending_g` → `ANIM_NEXT_TAG` →
`animation_for_next_tag` = NONE → start = destination → `inv_og_distance = inf → 0` →
`progress = 1 - 0 = 1` on the first step → no visible animation, but `animation_is_tag = ANIM_SLOW`
and stiffness 200 are selected for that (empty) animation, and `picom.c:738-748` becomes live for
that step: since `animation_is_tag > ANIM_IN_TAG` and `g.width == 0 || ...` is false (size is the
full size) the block is skipped. Net effect: instant appearance. Port faithfully by keeping the
same fields; do not special-case.

### 4.4 Unmap (`win.c:2477-2546` `unmap_win_start`)
```
dwm_mask |= ANIM_UNMAP; was_damaged = ever_damaged; ever_damaged = false
already UNMAPPING/UNMAPPED: clear pending MAPPED flag if set; return
a.map_state = UNMAPPED; state = UNMAPPING
opacity_target_old = max(opacity_target, opacity_target_old); opacity_target = calc (→ 0)
if animations && animation_for_unmap_window != NONE && wintype.animation:
    dwm_mask = ANIM_UNMAP; init_animation(w)     // sets dest_* = (centre, 0, 0); start = current animation_*
    inv_og_distance = ...; progress = 0.0; release old_win_image
if !redirected || !was_damaged: win_skip_fading(w)   // instant → unmap_win_finish
```
`unmap_win_finish` (`win.c:2218-2253`): state=UNMAPPED, release pixmap + old pixmap, velocities=0,
progress=1.0, clear IMAGE_ERROR, set POSITION_STALE|SIZE_STALE (so the next map animates).

### 4.5 Destroy (`win.c:2415-2475` `destroy_win_start`)
Removes from the id hash immediately; unmanaged or UNMAPPED → `destroy_win_finish` now. Otherwise:
clear IMAGES_STALE; if SIZE/POSITION stale add damage; clear all *_STALE/FACTOR/CLIENT flags;
state=DESTROYING; map_state=UNMAPPED; in_openclose=true; if !redirected → skip fading.
No new animation is initialised here: the zoom-out set up by the preceding `unmap_win_start`
(if any) now runs because DESTROYING passes `win_is_mapped_in_x`. If a window is destroyed
without a preceding unmap (X does send UnmapNotify first for mapped windows, but picom may not
have processed it yet — both events are handled in order from the queue, so unmap always
precedes), it fades out at its current geometry.

## 5. How animated geometry is painted (`src/backend/backend.c:129-456`)

`w->g` **is** the animated geometry (paint_preprocess overwrites it every step), `widthb/heightb`
follow it, and `bounding_shape` is a plain rect during animation. `paint_all_new`:
- `reg_bound = bounding_shape + (g.x, g.y)`; `reg_paint_in_bound = reg_bound ∩ reg_paint`.
- image properties set every frame: OPACITY = `w->opacity`, CORNER_RADIUS = `w->corner_radius`;
  if radius ≠ 0: BORDER_WIDTH = `g.border_width` or, if 0, `min(frame_extents.left,right,bottom)`;
  `old_win_image` (if any) gets border 0 and radius 0. CUSTOM_SHADER = NULL.
- `opacity*MAX_ALPHA < 1` → skip body.
- `is_animating = 0 < progress < 1` (`backend.c:414`).
  - not animating: `compose(win_image, (g.x,g.y), NULL, (g.x+widthb, g.y+heightb), reg_paint_in_bound, reg_visible, true)`.
  - animating with `old_win_image`: `is_focused = win_is_focused_raw || (focused && opacity_is_set)`;
    `resizing = g.w != pending_g.w || g.h != pending_g.h`;
    `process_window_for_painting(win_image, alpha = is_focused ? 1.0 : (opacity >= 1 ? 1.0 : progress))`;
    if `resizing && (!is_focused || !opacity_is_set)`: `process_window_for_painting(old_win_image, 1 - progress)`.
  - animating without `old_win_image` (fresh map, unmap/destroy): `process_window_for_painting(win_image, 1.0)`.
- `process_window_for_painting` (`backend.c:51-101`): clones the image restricted to the
  visible local region, sets OPACITY = `additional_alpha * w->opacity`, applies
  `IMAGE_OP_APPLY_ALPHA` with factor 1.0 over the *frame* region (no-op with factor 1 — verify in
  `gl_image_op`), composes to `(g.x,g.y)..(g.x+widthb, g.y+heightb)`, releases the clone.
  So the visual difference between the two paths is only the alpha multiplier and the
  per-frame clone (the compose destination is the same scaled rect). The GL notes document how
  `compose` stretches the texture to `dest_coord`.

Which windows have `old_win_image`? Only mapped windows that receive a ConfigureNotify (§4.1
`ANIM_IN_TAG`) or a re-map while `reg_ignore_valid` (clone of the *current* image). For a
resized window the old texture fades out (`1 - progress`) over the new one fading in
(`progress`), unless the window is focused *and* has an opacity rule.

## 6. Opacity ↔ animation interactions to preserve

- Map: state MAPPING, opacity starts at 0 (`fill_win`: `.opacity = 0`; `unmap_win_finish` leaves
  opacity at 0 after the fade-out), target from `win_calc_opacity_target`. Fade-in (≈250 ms)
  and zoom-in run concurrently; the zoom's termination (≈2.3 s) snaps opacity to the target
  (no-op by then).
- Close: fade-out (target 0) and zoom-out concurrently; the zoom hits size 0 after ≈126 ms and
  snaps opacity to 0, ending the fade early and destroying the window.
- Workspace-switch unmap (no destroy): fade-out only, ≈250 ms, at the full geometry
  (`init_animation` still ran, so `animation_dest_*` = 0×0 and `progress = 0`, but no stepping).
  On `unmap_win_finish` progress is forced to 1 and velocities to 0; the `animation_center_*`,
  `animation_w/h` keep their pre-unmap values (full size at old centre), which become the start
  of the next map's animation only via the `ANIM_IN_TAG`/`ANIM_NEXT_TAG` branches; a normal
  re-map goes through `init_animation` which resets them to (centre, 0, 0).
- `win_calc_opacity_target` (`win.c:1043-1080`) returns 0 for UNMAPPED/UNMAPPING/DESTROYING
  and for FADING-with-ANIM_FADE (unreachable here).
- `win_update_opacity_target` (`win.c:2683-2732`) state transitions when the target changes:
  MAPPED → FADING (`opacity_target_old = old target`); MAPPING with `opacity >= new target` →
  `map_win_finish` then FADING; FADING crossing direction → update `opacity_target_old`.
  If not redirected → skip fading (instant).
- `win_calc_mode` (`win.c:999-1027`): opacity < 1 → TRANS; else alpha visual logic
  (client alpha → TRANS; frame with alpha → FRAME_TRANS; else SOLID). With active-opacity 0.99
  every focused window without an opacity property is TRANS, which affects `reg_ignore` and
  unredirection (see corners/unredir notes).

## 7. Damage during animation

- Before geometry update, if the window was painted last frame and geometry changed:
  `add_damage_from_win(w)` (`win.c:286`: `win_extents` = `(g.x, g.y, widthb, heightb)` ∪ shadow
  extents; shadow off) using the **old** `g`/`widthb`.
- After: same call with the new `g`/`widthb`, plus `reg_ignore_valid = false`.
- `add_damage` (`picom.c:171`) unions into `ps->damage` (the current ring slot) — see GL notes
  for the ring/buffer-age handling.
- Opacity change of a painted window: `add_damage_from_win` (`picom.c:790-792`).
- `to_paint` flip: damage + `reg_ignore_valid = false` (`picom.c:873-876`).

## 8. `to_paint` rules (`picom.c:836-867`)
Not painted if: state UNMAPPED; or never damaged and state ∉ {UNMAPPING, DESTROYING}; or
`g.x + g.width < 1 || g.y + g.height < 1 || g.x >= root_w || g.y >= root_h`; or
`opacity * MAX_ALPHA < 1 && !blur_background` (MAX_ALPHA = 255, `common.h`); or IMAGE_ERROR flag.
Note the off-screen test uses `g.width`, not `widthb`.
