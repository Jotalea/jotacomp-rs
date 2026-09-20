# Window lifecycle state machine & X event handling — exact behavior of jotacomp

Reference: repo `/home/jotalea/workspace/jotacomp`, branch `rewrite`, HEAD `8abeacf` ("debloat").
All citations are `file:line` against that tree. Read-only analysis; nothing in `src/` was modified.

Scope: window lifecycle state machine, the deferred-flag update mechanism, X event handling,
stacking, client-window tracking, damage, pixmap handling. **Not** covered: the spring
integration math for animations and the fade stepping arithmetic (owned by another note) —
but every *transition* that starts/stops a fade or an animation **is** covered here.

---

## 0. Naming map (the task prompt names several symbols that do not exist on this branch)

Do not grep the C for these; they are inventions or upstream/other-fork names.

| Name in the task | Actual name here |
|---|---|
| `oldX` / `oldY` | do not exist. Animation position is `animation_center_x/_y` + `animation_w/_h`, target is `animation_dest_center_x/_y`, `animation_dest_w/_h` (`src/win.h:191-197`) |
| `randr_mon_*` struct fields | **not fields.** `randr_mon_center_x/_y` are function-local `static int32_t` inside `init_animation` (`src/win.c:479`). The only per-window field is `int randr_monitor` (`src/win.h:141`) |
| `WIN_FLAGS_PIXMAP_ERROR` | `WIN_FLAGS_IMAGE_ERROR = 4` (`src/win_defs.h:79`) |
| `win_finalize_transitions` | `win_check_fade_finished` (`src/win.c:2553`) |
| `win_map_start` | only `map_win_start` (`src/win.c:2608`) |
| `win_damage` | no such function. Damage entry points are `repair_win` (`src/event.c:580`) and `add_damage_from_win` (`src/win.c:286`) |
| `rebuild_reg_ignore` / `win_rebuild_reg_ignore` | no function. `reg_ignore` is built inline in the 2nd loop of `paint_preprocess` (`src/picom.c:814`, `889-911`) |
| `win_get_bounding_shape_updated` | `win_update_bounding_shape` (`src/win.c:2049`) + inline `win_get_bounding_shape_global_by_val` (`src/win.h:506`) |
| `ev_screen_change_notify` | no function; handled inline in `ev_handle`'s `default:` branch (`src/event.c:743-747`) |
| `WIN_FLAGS_PROPERTY_STALE` etc. | these do exist, see §1 |

The `static` storage class on `randr_mon_center_x/_y` and on `anim_x/anim_y/anim_w/anim_h`
(`src/win.c:479`, `src/win.c:492`) is **not observable**: every branch of
`src/win.c:480-491` assigns both centers before use, and `anim_*` are assigned at
`src/win.c:501-502` before use. A Rust port can use plain locals.

---

## 1. `src/win_defs.h` — enums and flags

### 1.1 `wintype_t` (`src/win_defs.h:4-21`)

`WINTYPE_UNKNOWN, DESKTOP, DOCK, TOOLBAR, MENU, UTILITY, SPLASH, DIALOG, NORMAL,
DROPDOWN_MENU, POPUP_MENU, TOOLTIP, NOTIFICATION, COMBO, DND, NUM_WINTYPES` — index 0 is
`UNKNOWN`, and `NUM_WINTYPES` is the array bound for `ps->o.wintype_option[]` and
`ps->atoms_wintypes[]`. Name strings: `WINTYPES[]` at `src/picom.c:75-79`.
Order matters: `is_transient()` compares against `WINTYPE_NORMAL` by ordinal
(`src/win.c:182`), and `OPEN_WINDOW_ANIMATION_ZOOM` is compared by ordinal at
`src/win.c:509` / `src/picom.c:741`.

### 1.2 `winmode_t` (`src/win_defs.h:24-28`)

| Value | Meaning |
|---|---|
| `WMODE_TRANS` | Window body is (potentially) transparent. Set when `opacity < 1.0`, or the window has an ARGB visual and (no client window, or the client also has alpha) |
| `WMODE_FRAME_TRANS` | Body opaque, frame not. Only reachable when the WM frame has an ARGB visual, the client does not, and `win_has_frame(w)` is true |
| `WMODE_SOLID` | Fully opaque including frame |

Computed by `win_calc_mode` (`src/win.c:999-1027`). Note: the upstream
`frame_opacity != 1.0 && win_has_frame(w) → WMODE_FRAME_TRANS` clause was **deleted** by
the `debloat` commit, so `frame-opacity` no longer produces `WMODE_FRAME_TRANS`.
`mode` drives `reg_ignore` accumulation (`src/picom.c:895-911`) and blur region choice
(`src/backend/backend.c:269-331`).

### 1.3 `winstate_t` (`src/win_defs.h:55-68`), with the canonical transition table at `src/win_defs.h:30-54`

| State | Meaning |
|---|---|
| `WSTATE_UNMAPPING` | Fading out because the window was unmapped |
| `WSTATE_DESTROYING` | Fading out because the window was destroyed (X window already gone) |
| `WSTATE_MAPPING` | Fading in after a map |
| `WSTATE_FADING` | Mapped, but opacity is not at target (opacity change, e.g. focus change) |
| `WSTATE_MAPPED` | Mapped, no fading in progress. Invariant: `opacity == opacity_target` |
| `WSTATE_UNMAPPED` | Unmapped, no fading. Invariant: `opacity == opacity_target` (both 0) |

Windows are created in `WSTATE_UNMAPPED` (`src/win.c:1657`). `DESTROYED` in the table means
the `struct win` is `free()`d.

Transition edges actually implemented (all in `src/win.c` unless noted):

- `UNMAPPED → MAPPING` : `map_win_start` (`2658`)
- `UNMAPPING → UNMAPPED` (via skip) then `→ MAPPING` : `map_win_start` calls `win_skip_fading` first (`2627-2637`)
- `MAPPING → MAPPED` : `map_win_finish` from `win_check_fade_finished` (`2321-2324`, `2563`)
- `MAPPING → FADING` : `win_update_opacity_target` when opacity already reached the new target (`2700-2713`, calls `map_win_finish` then sets `FADING`)
- `MAPPED → FADING` : `win_update_opacity_target` (`2691-2699`)
- `FADING → MAPPED` : `win_check_fade_finished` (`2564`)
- `{MAPPED,MAPPING,FADING} → UNMAPPING` : `unmap_win_start` (`2511`)
- `UNMAPPING → UNMAPPED` : `unmap_win_finish` from `win_check_fade_finished` (`2220`, `2561`)
- `{anything but UNMAPPED} → DESTROYING` : `destroy_win_start` (`2463`)
- `DESTROYING → freed` : `destroy_win_finish` from `win_check_fade_finished` (`2562`)
- `UNMAPPED → freed` : `destroy_win_start` short-circuits straight to `destroy_win_finish` (`2430-2435`)
- `FADING` also set directly inside `init_animation` when `enable_fading_next_tag` (`512`) — **dead in this build**, see §3.3.

Two derived predicates:

- `win_is_real_visible` (`src/win.c:125-128`): `state != UNMAPPED && != DESTROYING && != UNMAPPING`. "Real content visible" — a fading-out window paints a cached image, so it is *not* real-visible. Gate for processing flags.
- `win_is_mapped_in_x` (`src/win.c:2987-2990`): `MAPPING || FADING || MAPPED || DESTROYING || (flags & WIN_FLAGS_MAPPED)`. Note it includes `DESTROYING` — this is what keeps a destroy animation stepping in `paint_preprocess` (`src/picom.c:619`) — and it *excludes* `UNMAPPING`, so unmap animations are gated differently (they get in via the same check only while `WIN_FLAGS_MAPPED` is somehow set; in practice an unmapping window's spring is not stepped, only its fade runs). Also used by `repair_win`'s assertion (`src/event.c:582`).

### 1.4 `enum win_flags` (`src/win_defs.h:70-97`)

| Flag | Value | Meaning |
|---|---|---|
| `WIN_FLAGS_PIXMAP_STALE` | 1 | Window pixmap out of date; rebind in `win_process_image_flags` |
| `WIN_FLAGS_PIXMAP_NONE` | 2 | No pixmap currently bound (sanity/consistency tracking) |
| `WIN_FLAGS_IMAGE_ERROR` | 4 | Binding images failed; window is skipped for painting |
| `WIN_FLAGS_SHADOW_STALE` | 8 | Shadow out of date |
| `WIN_FLAGS_SHADOW_NONE` | 16 | No shadow image generated |
| `WIN_FLAGS_CLIENT_STALE` | 32 | Client window needs re-detection (`win_recheck_client`) |
| `WIN_FLAGS_MAPPED` | 64 | X mapped the window; we still owe it a `map_win_start` |
| `WIN_FLAGS_PROPERTY_STALE` | 128 | At least one bit in `stale_props` is set |
| `WIN_FLAGS_SIZE_STALE` | 256 | Unhandled size/shape change |
| `WIN_FLAGS_POSITION_STALE` | 512 | Unhandled x/y change |
| `WIN_FLAGS_FACTOR_CHANGED` | 1024 | Something changed that rule evaluation depends on |

Composites: `WIN_FLAGS_IMAGES_STALE = PIXMAP_STALE | SHADOW_STALE` (`src/win_defs.h:99-100`);
`WIN_FLAGS_IMAGES_NONE = PIXMAP_NONE | SHADOW_NONE` (`src/win_defs.h:102`).
`fill_win` initializes `flags = WIN_FLAGS_IMAGES_NONE` (`src/win.c:1667`).

---

## 2. `struct managed_win` (`src/win.h:116-301`) — full field inventory

`struct win` (the unmanaged base, `src/win.h:80-93`):

- `hh` — uthash handle for `ps->windows` (keyed by `id`).
- `stack_neighbour` — intrusive list node in `ps->window_stack`.
- `id` — the top-level (frame) window XID.
- `destroyed:1` — X-side destroyed.
- `is_new:1` — got `CreateNotify`, not yet queried (`fill_win` pending).
- `managed:1` — this is really a `struct managed_win`. Always false while `is_new`.

`struct win_geometry` (`src/win.h:95-101`): `int16_t x, y; uint16_t width, height, border_width`.
`x/y` are global coords of the **outer** top-left (border included); `width/height` exclude the border.

### 2.1 Identity / geometry

| Field | Meaning |
|---|---|
| `base` (`118`) | embedded `struct win` |
| `g` (`137`) | **current, possibly animation-interpolated** geometry, body excluding border |
| `pending_g` (`139`) | geometry as last reported by X (`ConfigureNotify` / initial `GetGeometry`); the animation destination |
| `a` (`135`) | `xcb_get_window_attributes_reply_t` — `map_state`, `override_redirect`, `visual`, `_class` are used |
| `widthb`, `heightb` (`179`) | cached `g.width + 2*border_width`, `g.height + 2*border_width` |
| `randr_monitor` (`141`) | index into `ps->randr_monitor_regs`, or `-1` |
| `pictfmt` (`143`) | render pict format of the frame visual |
| `client_pictfmt` (`145`) | render pict format of the client visual |
| `stacking_rank` (`127`) | number of to-paint windows above this one, assigned in `paint_preprocess` |
| `prev_trans` (`125`) | next **higher** to-paint window; the paint list is walked through this pointer |

### 2.2 State

| Field | Meaning |
|---|---|
| `state` (`133`) | `winstate_t`, see §1.3. Our mapped state, not X's |
| `mode` (`147`) | `winmode_t`, see §1.2 |
| `to_paint` (`185`) | was painted last frame (set at the end of `paint_preprocess`) |
| `in_openclose` (`189`) | true from creation until first `map_win_finish`; re-set true by `destroy_win_start` |
| `bounding_shaped` (`181`) | has a non-trivial X Shape bounding region |
| `rounded_corners` (`183`) | heuristic "shape looks like rounded corners" (`win_has_rounded_corners`, `src/win.c:841`); only updated when `detect_rounded_corners` |
| `unredir_if_possible_excluded` (`187`) | cached `c2_match` against `unredir_if_possible_blacklist` |
| `dwm_mask` (`174`) | one-shot animation-intent bits, see §2.5 |
| `animation_is_tag` (`207`) | animation-classification bits, see §2.5 |

### 2.3 Client / properties

| Field | Meaning |
|---|---|
| `client_win` (`211`) | XID of the client (the descendant carrying `WM_STATE`), or `w->base.id` if none found, or `XCB_NONE` when unmarked |
| `window_type` (`213`) | `wintype_t` from `_NET_WM_WINDOW_TYPE` with EWMH fallback |
| `wmwin` (`217`) | looks like a WM frame: no descendant has `WM_STATE` **and** not override-redirect |
| `leader` (`219`) | raw leader XID from `WM_TRANSIENT_FOR` (preferred) or `WM_CLIENT_LEADER` |
| `cache_leader` (`221`) | resolved topmost leader (recursive, max depth 20) |
| `name` (`231`) | `_NET_WM_NAME`, falling back to `WM_NAME` |
| `class_instance` (`233`) | `WM_CLASS[0]` |
| `class_general` (`235`) | `WM_CLASS[1]` |
| `role` (`236`) | `WM_WINDOW_ROLE` |
| `frame_extents` (`269`) | `_NET_FRAME_EXTENTS` (left,right,top,bottom) |
| `prop_shadow` (`290`) | `_COMPTON_SHADOW`, `-1` when absent |
| `stale_props` (`157`) | bitmap of stale property atoms, indexed by raw atom id |
| `stale_props_capacity` (`159`) | number of `uint64_t` words allocated for `stale_props` |

### 2.4 Opacity / fade / focus

| Field | Meaning |
|---|---|
| `opacity` (`241`) | current, animated by `run_fade` |
| `opacity_target` (`243`) | target computed by `win_calc_opacity_target` |
| `opacity_target_old` (`245`) | value being faded *away from*; used to scale blur opacity during fades (`src/backend/backend.c:284-303`) |
| `has_opacity_prop` (`249`) | `_NET_WM_WINDOW_OPACITY` present on frame or client |
| `opacity_prop` (`251`) | raw 32-bit value of that property |
| `opacity_is_set` (`253`) | an `opacity-rule` matched |
| `opacity_set` (`255`) | the rule's opacity (0..1) |
| `focused` (`225`) | effective focus after rules/forces |
| `focused_force` (`227`) | D-Bus override (`switch_t`, `UNSET` default) |
| `fade_force` (`263`) | D-Bus fade override |
| `fade_excluded` (`265`) | cached `c2_match` against `fade_blacklist` |
| `shadow_force` (`275`) | D-Bus shadow override |

### 2.5 Animation

| Field | Meaning |
|---|---|
| `animation_center_x`, `animation_center_y` (`191`) | current interpolated **center** of the window rect |
| `animation_dest_center_x`, `animation_dest_center_y` (`192`) | destination center |
| `animation_w`, `animation_h` (`193`) | current interpolated size |
| `animation_dest_w`, `animation_dest_h` (`194`) | destination size |
| `animation_velocity_x/_y/_w/_h` (`196-197`) | spring velocities |
| `animation_progress` (`199`) | 0→1; `NAN` disables stepping; `1.0` means finished. `fill_win` initializes it to **1.0** (commit `893a4e8`) |
| `animation_inv_og_distance` (`202`) | `1 / sqrt(dx²+dy²+dw²+dh²)` at animation start, `0` if that was infinite; used to derive `animation_progress` |
| `animation_is_tag` (`207`) | bits `ANIM_IN_TAG=1`, `ANIM_SLOW=2`, `ANIM_FAST=4`, `ANIM_FADE=8` (`src/win.h:110-113`). Selects stiffness (`src/picom.c:628-633`) |
| `dwm_mask` (`174`) | bits `ANIM_PREV_TAG=1`, `ANIM_NEXT_TAG=2`, `ANIM_UNMAP=4`, `ANIM_SPECIAL_MINIMIZE=8` (`src/win.h:105-108`) |
| `old_win_image` (`121`) | clone of the window image taken at animation start, cross-faded against the live image while `0 < animation_progress < 1` (`src/backend/backend.c:414-451`) |

There is **no** `randr_mon_*` field; see §0. `randr_monitor` is the only RandR state on the window.

Reachability of the mask bits in this build (verified by exhaustive grep):

- `ANIM_UNMAP` — set at `src/win.c:2478` (`unmap_win_start` entry, `|=`) and re-assigned at `src/win.c:2516`. Cleared at `src/win.c:2611` (`map_win_start`) and `src/win.c:711`. **Live.**
- `ANIM_NEXT_TAG` — set only at `src/win.c:681`. **Live** (fires when a window becomes visible with `g == pending_g`).
- `ANIM_PREV_TAG` — **never set** (the y-sign heuristic that set it was deleted by `d6197fa`). `src/win.c:610` and `src/win.c:620` are dead.
- `ANIM_SPECIAL_MINIMIZE` — **never set** (only set in the deleted prev-tag branch). `src/win.c:593` is dead and `src/win.c:688`'s condition is always true.
- `ANIM_IN_TAG` — set at `src/win.c:702`. **Live.**
- `ANIM_SLOW` / `ANIM_FAST` — set at `src/win.c:509` only under `ANIM_NEXT_TAG`. **Live.**
- `ANIM_FADE` — **never set** (removed by `d6197fa`). Therefore: `src/win.c:1053` (the `WSTATE_FADING && ANIM_FADE → return 0` branch of `win_calc_opacity_target`) is dead; `src/picom.c:634`'s `!(… & ANIM_FADE)` is always true; the `ANIM_FADE` half of `src/picom.c:738` is always false.

### 2.6 Rendering

| Field | Meaning |
|---|---|
| `win_image` (`120`) | backend image bound to the window's named pixmap. Only valid when `state != UNMAPPED` |
| `old_win_image` (`121`) | see §2.5 |
| `shadow_image` (`122`) | backend shadow image; **survives unmap**, freed only in `destroy_win_finish` / `win_release_images` |
| `mask_image` (`123`) | bounding-shape + corner-radius mask; rebuilt lazily in `paint_all_new` |
| `damage` (`153`) | `xcb_damage_damage_t` handle created in `fill_win` |
| `ever_damaged` (`149`) | has received at least one DamageNotify; gates painting |
| `pixmap_damaged` (`151`) | damaged since last paint (set in `repair_win`) |
| `paint` (`155`), `shadow_paint` (`287`) | legacy-backend `paint_t`; still allocated/freed but unused by the GLX new backend |
| `bounding_shape` (`163`) | bounding region in **local** coords (origin = outer top-left) |
| `flags` (`165`) | `enum win_flags` bitset (§1.4) |
| `reg_ignore` (`175`) | ref-counted region, **global** coords, obscured by everything above; excludes this window's own body. `NULL` = not computed |
| `reg_ignore_valid` (`177`) | the `reg_ignore` of all windows *below* this one is valid |
| `corner_radius` (`258`) | effective rounding radius for this window |
| `border_col[4]` (`259`) | border colour cache, reset to `-1.0` when rounding is enabled |
| `shadow` (`273`) | should have a shadow |
| `shadow_opacity` (`277`) | `ps->o.shadow_opacity * w->opacity`, recomputed each frame |
| `shadow_dx/_dy` (`279-281`), `shadow_width/_height` (`283-285`) | shadow geometry, recomputed in `win_on_win_size_change` |
| `blur_background` (`293`) | should blur behind |
| `glx_blur_cache`, `glx_texture_bg` (`297-299`) | legacy OpenGL backend only |

### 2.7 Rules caches

Fields whose only purpose is to memoize a `c2_match` so rules are not re-evaluated per frame,
all refreshed by `win_on_factor_change` (`src/win.c:1356-1380`):
`focused` (focus rules + `mark_wmwin_focused` / `mark_ovredir_focused` + leader group),
`fade_excluded`, `unredir_if_possible_excluded`, `opacity_is_set` + `opacity_set`
(from `win_update_opacity_rule`, `src/win.c:1334-1349`), `corner_radius`
(`win_determine_rounded_corners`, `src/win.c:1311-1329`), `blur_background`
(`win_determine_blur_background`, `src/win.c:1287-1306`), `shadow`
(`win_determine_shadow`, `src/win.c:1203-1224`).

---

## 3. Lifecycle functions in `src/win.c`

### 3.1 Two-phase creation: `add_win` / `add_win_top` / `add_win_above` / `fill_win`

`add_win(ps, id, prev)` — `src/win.c:1600-1616`. Cheap, no X round-trips.

1. Assert the id is not already in `ps->windows` (`1603-1604`).
2. `cmalloc(struct win)` (`1606`).
3. `list_insert_after(prev, &new_w->stack_neighbour)` (`1607`).
4. `id = id; managed = false; is_new = true; destroyed = false` (`1608-1611`).
5. `HASH_ADD_INT(ps->windows, id, new_w)` (`1613`).
6. `ps->pending_updates = true` (`1614`) — schedules the critical section that will call `fill_win`.

`add_win_top(ps, id)` — `src/win.c:1619-1621`: `add_win(ps, id, &ps->window_stack)`, i.e. insert
immediately after the list sentinel = **topmost**.

`add_win_above(ps, id, below)` — `src/win.c:1625-1641`:
1. Look up `below` in `ps->windows`.
2. If not found **and** the stack is non-empty → `return NULL` (inconsistent state, nothing added).
3. If not found and the stack is empty → `add_win_top`.
4. Else `add_win(ps, id, w->stack_neighbour.prev)` → inserted immediately *before* `below` in the top-to-bottom list, i.e. **above** it.

`fill_win(ps, w)` — `src/win.c:1646-1852`. Runs **inside the server grab** from
`handle_new_windows` (`src/picom.c:1351-1369`). Returns the (possibly new) `struct win *`;
the caller must not reuse the old pointer.

1. `assert(!w->destroyed); assert(w->is_new)`; then `w->is_new = false` (`1733-1736`).
2. If `w->id == ps->overlay` → return unmanaged (`1739-1741`).
3. If a managed win with the same id already exists → log and return that one (`1743-1749`).
4. `xcb_get_window_attributes`. On failure, or `map_state == UNVIEWABLE` (window gone or reparented away) → stay unmanaged, return (`1752-1763`).
5. If `_class == INPUT_ONLY` → `managed = false`, keep it in the stack for stacking purposes only, return (`1765-1771`).
6. `cmalloc(struct managed_win_internal)`; `*new = win_def` (the big static template at `1647-1731`); `new->base = *w; new->base.managed = true; new->a = *a`; `pixman_region32_init(&new->bounding_shape)` (`1774-1784`).
   Template highlights: `state = WSTATE_UNMAPPED` (`1657`), `in_openclose = true` (`1658`),
   `animation_progress = 1.0` (`1664`, commit `893a4e8`), `animation_inv_og_distance = NAN` (`1665`),
   `reg_ignore_valid = false` (`1666`), `flags = WIN_FLAGS_IMAGES_NONE` (`1667`),
   `randr_monitor = -1` (`1698`), `mode = WMODE_TRANS` (`1699`), `client_win = XCB_NONE` (`1701`),
   `opacity = opacity_target = 0` (`1707-1708`), all three `switch_t` forces `UNSET` (`1673-1675`).
7. `xcb_get_geometry` → written into **`pending_g`**, not `g` (`1789-1804`). On failure, `free(new)` and return the old unmanaged `w` (**leaks the list/hash entry's managed upgrade**, and the window stays unmanaged).
8. `new->damage = x_new_id`; `xcb_damage_create(..., XCB_DAMAGE_REPORT_LEVEL_NON_EMPTY)`. On error, `free(new)` and return (`1807-1816`).
9. Set the frame event mask: `determine_evmask(ps, id, WIN_EVMODE_FRAME)` (`1819-1821`) — see §4.1.
10. If Shape exists, `xcb_shape_select_input(ps->c, id, 1)` (`1824-1826`).
11. `pictfmt = x_get_pictform_for_visual(a.visual)`; `client_pictfmt = NULL` (`1828-1829`).
12. `list_replace` the stack node, `HASH_REPLACE_INT` the hash entry, `free(w)` (`1831-1835`).
13. Set **all** initial stale flags: `CLIENT_STALE | SIZE_STALE | POSITION_STALE | PROPERTY_STALE | FACTOR_CHANGED` (`1839-1841`).
14. Mark this fixed atom list stale (`1842-1849`): `_NET_WM_WINDOW_TYPE`, `_NET_WM_WINDOW_OPACITY`, `_NET_FRAME_EXTENTS`, `WM_NAME`, `_NET_WM_NAME`, `WM_CLASS`, `WM_WINDOW_ROLE`, `_COMPTON_SHADOW`, `WM_CLIENT_LEADER`, `WM_TRANSIENT_FOR`.

Note `win_update_leader` is **not** called from `fill_win`. It is reached only via
`win_update_properties` when `WM_CLIENT_LEADER`/`WM_TRANSIENT_FOR` are stale
(`src/win.c:469-472`) or from `win_mark_client` when `track_leader` is on (`src/win.c:1461-1463`).
Because step 14 marks both leader atoms stale, the first `win_process_update_flags` after a map
does call it.

**Initial scan at startup** (`src/picom.c:2043-2066`): under a server grab,
`xcb_query_tree(root)`; children come bottom-to-top; for each `i`,
`add_win_above(ps, children[i], i ? children[i-1] : XCB_NONE)`. `i == 0` falls into the
"stack empty" path → `add_win_top`; each subsequent child is inserted above its predecessor,
reproducing X's order. Then `ps->pending_updates = true` (`src/picom.c:2073`).

`handle_new_windows` (`src/picom.c:1351-1369`) then, for each `is_new` window:
calls `fill_win`; if the result is managed and `a.map_state == VIEWABLE`, sets
`WIN_FLAGS_MAPPED` **and blindly sets `ever_damaged = true`** (`1359-1366`) — because the
window may have been damaged before the damage handle existed, and `paint_preprocess` refuses
to paint a window with `!ever_damaged` (`src/picom.c:838`).

**`9aa681a` "force resetting state of new windows"** is `w->dwm_mask = 0` at the very top of
`map_win_start` (`src/win.c:2611`). Without it, `unmap_win_start`'s `dwm_mask |= ANIM_UNMAP`
(`src/win.c:2478`) survives across an unmap→map cycle, and the next `init_animation` would
redirect `anim_x/anim_y/anim_w/anim_h` to the **destination** slots (`src/win.c:519-522`)
instead of the current ones — i.e. a freshly mapped window would animate to a zoomed-out
target instead of from one.

### 3.2 `map_win_start` (`src/win.c:2608-2678`)

Called from `win_process_update_flags` when `WIN_FLAGS_MAPPED` is set. Requires the server grab.

1. `assert(ps->server_grabbed)`; `w->dwm_mask = 0` (`2609-2611`).
2. If `a._class == INPUT_ONLY` → return (`2615-2617`).
3. `assert(state != WSTATE_DESTROYING)`; if state is not `UNMAPPED` and not `UNMAPPING` → warn "Mapping an already mapped window" and return (`2621-2625`).
4. If `state == WSTATE_UNMAPPING`: `win_skip_fading` (which runs `unmap_win_finish` → `UNMAPPED`), then `add_damage_from_win` so the previously-rendered fading-out window is erased (`2627-2637`).
5. `assert(state == WSTATE_UNMAPPED)` (`2639`).
6. `a.map_state = XCB_MAP_STATE_VIEWABLE` (`2649`).
7. `mode = win_calc_mode(w)` (`2652`).
8. `state = WSTATE_MAPPING`; `opacity_target_old = 0`; `opacity_target = win_calc_opacity_target(ps, w)` (`2658-2660`). This is the fade-in start; `opacity` is left at whatever it was (0 for a new window).
9. `win_set_flags(w, WIN_FLAGS_PIXMAP_STALE)` (`2673`) — the pixmap is bound later in `refresh_images`/`win_process_image_flags`.
10. If `!ps->redirected` → `CHECK(!win_skip_fading(ps, w))` — jump straight to `MAPPED` (`2675-2677`).

`map_win_start` does **not** touch `g`, `pending_g`, or the animation fields. The zoom-in
animation is set up in `win_process_update_flags` (§3.10) on the same pass, because `fill_win`
left `SIZE_STALE|POSITION_STALE` set.

`map_win_finish` (`src/win.c:2321-2324`): `in_openclose = false; state = WSTATE_MAPPED`.

### 3.3 `init_animation` (`src/win.c:477-633`) — the animation start hook

Not a lifecycle function per se, but it is what "starts an animation", so its state effects matter.

1. `CLEAR_MASK(w->animation_is_tag)` → 0 (`478`).
2. Resolve the monitor centre (`479-491`): if `randr_monitor == -1`, call `win_update_monitor`; if it is now valid use that monitor's extents centre `((x1+x2)/2, (y1+y2)/2)`, else fall back to `(root_width/2, root_height/2)`. If `randr_monitor` was already valid, use its extents centre.
3. Pick the animation (`493-517`):
   - If `wintype_option[window_type].animation != OPEN_WINDOW_ANIMATION_INVALID` **and** `dwm_mask == 0` → use the per-wintype animation. (Default per-wintype value *is* `INVALID`, set at `src/config.c:437-439`, so normally this is skipped.)
   - Otherwise → `ps->o.animation_for_open_window`.
   - Then: if `is_transient(ps, w)` → `ps->o.animation_for_transient_window`, **and the tag/unmap selection is skipped entirely** (this is the `else` introduced by `d6197fa`).
   - Else if `dwm_mask & ANIM_NEXT_TAG` → `animation_for_next_tag`, and `animation_is_tag |= (animation >= ZOOM ? ANIM_FAST : ANIM_SLOW)`; if `enable_fading_next_tag` → `opacity = 0; state = WSTATE_FADING` (**dead**: `enable_fading_next_tag` is never initialized or parsed in this build).
   - Else if `dwm_mask & ANIM_UNMAP` → `animation_for_unmap_window`.
4. `anim_x/_y/_w/_h` point at the **current** animation fields by default (`501-502`); if `dwm_mask & ANIM_UNMAP` they are **re-pointed at the `animation_dest_*` fields** (`519-522`). Note this redirect happens regardless of the transient branch above, so an unmapping transient window writes `animation_for_transient_window`'s shape into the destination slots.
5. `switch (animation)` writes the start (or destination) rect (`525-632`). `ZOOM` (`592-602`) sets the centre to the `pending_g` centre and `*anim_w = *anim_h = 0`. `NONE` (`526-531`) always writes the current fields directly, ignoring the `anim_*` redirect.

`is_transient` (`src/win.c:180-186`, added by `d6197fa`):
`(window_type != WINTYPE_NORMAL) || (window_type != WINTYPE_TOOLTIP && wid_has_prop(client_win, WM_TRANSIENT_FOR))`.
The first clause is written as `(t < NORMAL || t > NORMAL)`. Because `WINTYPE_NORMAL` is
ordinal 8 and everything from `DROPDOWN_MENU` up is greater, **every non-NORMAL window is
"transient"** here — including docks, menus and notifications. Only `WINTYPE_NORMAL` windows
fall through to the second clause.

### 3.4 `unmap_win_start` (`src/win.c:2477-2546`)

1. `w->dwm_mask |= ANIM_UNMAP` **before any assertions** (`2478`, from `d6197fa`).
2. Asserts: managed, not `INPUT_ONLY`; `assert(false)` if state is `DESTROYING` (`2479-2488`).
3. `was_damaged = w->ever_damaged; w->ever_damaged = false` (`2490-2491`).
4. If state is already `UNMAPPING` or `UNMAPPED`: if `WIN_FLAGS_MAPPED` is pending, just clear it (the map never happened) and return; otherwise warn + `assert(false)` and return (`2493-2505`).
5. `a.map_state = XCB_MAP_STATE_UNMAPPED`; `state = WSTATE_UNMAPPING` (`2510-2511`).
6. `opacity_target_old = fmax(opacity_target, opacity_target_old)`; `opacity_target = win_calc_opacity_target(...)` → 0, because `win_calc_opacity_target` returns 0 for `UNMAPPING` (`src/win.c:1050-1052`). **This starts the fade-out.**
7. If `ps->o.animations && animation_for_unmap_window != NONE && wintype_option[window_type].animation` (`2515`):
   - `dwm_mask = ANIM_UNMAP` (plain assignment, clearing anything else) (`2516`).
   - `init_animation(ps, w)` (`2517`) — with `ANIM_UNMAP` set this writes the *destination* rect.
   - Recompute `animation_inv_og_distance` from `dest − current`, `0` if infinite (`2519-2528`).
   - `animation_progress = 0.0` (`2530`) — **starts the animation.**
   - Release `old_win_image` if any (`2532-2536`).
8. If `!ps->redirected || !was_damaged` → `CHECK(!win_skip_fading(ps, w))`: skip straight to `unmap_win_finish`. A never-damaged window must not be painted, and a fading-out window is always painted, so fading has to be skipped (`2539-2545`).

### 3.5 `destroy_win_start` (`src/win.c:2415-2475`)

Returns `true` if the window was freed.

1. `HASH_DEL(ps->windows, w)` immediately — a future window with the same XID must not alias this one. The entry stays in `ps->window_stack` so it can keep being rendered while fading out (`2428`).
2. If unmanaged, or `state == WSTATE_UNMAPPED` → `destroy_win_finish` and return `true` (`2430-2435`).
3. Managed path (`2437-2466`):
   - `win_clear_flags(mw, WIN_FLAGS_IMAGES_STALE)` **before** changing state — there is no pixmap any more, and flag mutation on a `DESTROYING` window is a no-op (see §3.11), so it must happen first (`2445`).
   - If `SIZE_STALE|POSITION_STALE` were pending, `add_damage_from_win` with whatever geometry we have, since we can no longer query X (`2452-2454`).
   - Clear `SIZE_STALE | POSITION_STALE | PROPERTY_STALE | FACTOR_CHANGED | CLIENT_STALE` (`2458-2460`).
   - `state = WSTATE_DESTROYING`; `a.map_state = XCB_MAP_STATE_UNMAPPED`; `in_openclose = true` (`2463-2465`).
4. No `win_ev_stop` — the window is gone (`2468`).
5. If `!ps->redirected` → `return win_skip_fading(ps, mw)` (`2469-2472`), else `return false`.

Note: `destroy_win_start` does **not** call `init_animation`. A destroy animation only happens
if an `UnmapNotify` arrived first (the usual case: WMs unmap before destroying), which already
set up the unmap zoom. `win_calc_opacity_target` returns 0 for `DESTROYING`
(`src/win.c:1050-1052`), so the fade-out target is 0 either way. The window keeps being stepped
by `paint_preprocess` because `win_is_mapped_in_x` includes `DESTROYING` (`src/win.c:2988`).

### 3.6 `destroy_win_finish` (`src/win.c:2257-2319`) — frees `w`

1. `next_w = win_stack_find_next_managed(ps, &w->stack_neighbour)` (the managed window **below**), then `list_remove` (`2260-2261`).
2. If managed:
   - If `state != WSTATE_UNMAPPED` → `unmap_win_finish(ps, mw)` to release rendering resources (`2266-2274`).
   - Unmapping preserves the shadow, so release it here if present; then `win_release_mask` (`2277-2281`).
   - If `next_w` exists → `rc_region_unref(&next_w->reg_ignore); next_w->reg_ignore_valid = false` (`2290-2293`).
   - If `mw == ps->active_win` → `ps->active_win = NULL` (`2295-2304`).
   - `free_win_res(ps, mw)` (`2306`).
   - Walk the whole stack and null out any `w2->prev_trans == mw` (`2311-2315`).
3. `free(w)` (`2318`).

`free_win_res` (`src/win.c:1573-1596`): `free_win_res_glx`, `free_paint(&w->paint)`,
`free_paint(&w->shadow_paint)`, `pixman_region32_fini(&bounding_shape)`,
`xcb_damage_destroy(w->damage)` (with `set_ignore_cookie`, because `BadDamage` is expected),
`rc_region_unref(&reg_ignore)`, free `name`/`class_instance`/`class_general`/`role`,
free + reset `stale_props`/`stale_props_capacity`.

### 3.7 `unmap_win_finish` (`src/win.c:2218-2253`) — does **not** free `w`

1. `reg_ignore_valid = false`; `state = WSTATE_UNMAPPED` (`2219-2220`).
2. If a backend exists: release the pixmap and `old_win_image` (unless `PIXMAP_NONE`). **The shadow image is deliberately kept** (`2223-2234`).
3. Force the animation to completion: all four velocities `= 0`, `animation_progress = 1.0` (`2237-2241`).
4. `free_paint(&w->paint); free_paint(&w->shadow_paint)` (`2243-2244`).
5. `win_clear_flags(w, WIN_FLAGS_IMAGE_ERROR)` — retry binding next time it is mapped (`2247`).
6. **`win_set_flags(w, WIN_FLAGS_POSITION_STALE)` and `WIN_FLAGS_SIZE_STALE`** (`2251-2252`) so the window is re-animated when it reappears. This is what guarantees the re-map goes through the animation-init branch of `win_process_update_flags`.

Note it does not reset `ever_damaged` — `unmap_win_start` already did (`2491`).

### 3.8 `win_check_fade_finished` (`src/win.c:2553-2570`) — the transition driver

Returns `true` if the window was destroyed and freed.

1. If `state == MAPPED || UNMAPPED` → `assert(opacity_target == opacity)`; return `false` (no fade in progress).
2. If `opacity == opacity_target`, switch on state:
   - `UNMAPPING` → `unmap_win_finish`, return `false`
   - `DESTROYING` → `destroy_win_finish`, return **`true`**
   - `MAPPING` → `map_win_finish`, return `false`
   - `FADING` → `state = WSTATE_MAPPED`
   - default → `unreachable`
3. Otherwise return `false`.

Called once per window per frame from `paint_preprocess` (`src/picom.c:795-798`) after
`run_fade`, with `win_stack_foreach_managed_safe` so the free is safe.

### 3.9 `win_skip_fading` (`src/win.c:2576-2584`)

1. If `state == MAPPED || UNMAPPED` → assert consistency, return `false`.
2. `opacity = opacity_target` (`2582`).
3. `return win_check_fade_finished(ps, w)`.

Call sites: `map_win_start` (`2628`), `unmap_win_start` (`2544`), `destroy_win_start` (`2471`),
`win_update_opacity_target` (`2730`), `ev_reparent_notify` (`src/event.c:346`),
`destroy_backend` (`src/picom.c:382`), and the `first_frame` loop in `draw_callback_impl`
(`src/picom.c:1457-1459`) — that last one exists because windows unmapped/destroyed during the
first `handle_pending_updates` would otherwise be painted without a pixmap.

Note `win_skip_fading` only skips the **opacity** fade. It does not touch `animation_progress`
(except indirectly, if it routes into `unmap_win_finish`, which does set it to 1.0).

### 3.10 `win_process_update_flags` (`src/win.c:636-781`) — the non-image flag phase

Called for every managed window from `refresh_windows` (`src/picom.c:1371-1375`) inside the grab.
**Order is load-bearing.**

1. `was_visible = win_is_real_visible(w)` — captured *before* the map is processed (`639`).
2. If `WIN_FLAGS_MAPPED` → `map_win_start(ps, w)`, clear the flag (`643-646`).
3. If `!win_is_real_visible(w)` now → **return**. Flags of invisible windows are deferred until they map (`648-651`).
4. If `WIN_FLAGS_CLIENT_STALE` → `win_recheck_client`, clear flag (`655-658`). Comment at `653-654`: must come first, because later property updates read from `client_win`.
5. If `SIZE_STALE | POSITION_STALE` (any) — `661`:
   1. If `was_visible` → `add_damage_from_win` to erase the old extents (`662-673`). Skipped when the window was just mapped, since `map_win_start` already damaged the interrupted fade.
   2. If `win_should_animate(ps, w)` (`678`):
      - `win_update_bounding_shape(ps, w)` (`679`).
      - If `!was_visible` **and** `g` equals `pending_g` in x, y, width, height → `dwm_mask |= ANIM_NEXT_TAG` (`680-682`). This is the `d6197fa` replacement for the old y-sign tag heuristic.
      - If `!was_visible || dwm_mask` (`684`): `init_animation(ps, w)` (`687`); then unless `ANIM_SPECIAL_MINIMIZE` (always true — that bit is dead): set `animation_dest_*` from `pending_g` and **overwrite `w->g` with the animation start rect** — `g.x = round(center_x − w/2)`, `g.y = round(center_y − h/2)`, `g.width = round(animation_w)`, `g.height = round(animation_h)` (`688-699`). For `zoom` this collapses `g` to a zero-size rect at the `pending_g` centre.
      - Else (already visible, plain move/resize): `animation_is_tag = ANIM_IN_TAG`; set `animation_dest_*` from `pending_g`; leave `g` alone so the spring interpolates from the current rect (`701-709`).
      - `CLEAR_MASK(w->dwm_mask)` (`711`); `g.border_width = pending_g.border_width` (`712`).
      - Compute `animation_inv_og_distance = 1/sqrt(dx²+dy²+dw²+dh²)`, `0` if infinite (`713-722`).
      - **Snapshot `old_win_image`** but only if `w->reg_ignore_valid` (`730-742`): release any previous clone, then `clone_image(win_image, &bounding_shape)`. The `reg_ignore_valid` guard is explained at `724-729`: a `ShapeNotify` fires quickly on new windows (e.g. Firefox menus) and sets `SIZE_STALE` *and* `reg_ignore_valid = false`; grabbing the image then would capture a broken frame.
      - `animation_progress = 0.0` (`744`) — **animation starts here.**
   3. Else (`win_should_animate` false): `w->g = w->pending_g` — instant geometry apply (`745-747`).
   4. If `WIN_FLAGS_SIZE_STALE` → `win_on_win_size_change`, `win_update_bounding_shape`, `damaged = true`, clear flag (`749-754`).
   5. If `WIN_FLAGS_POSITION_STALE` → `damaged = true`, clear flag (`756-759`).
   6. `win_update_monitor(ps->randr_nmonitors, ps->randr_monitor_regs, w)` (`761`).
6. If `WIN_FLAGS_PROPERTY_STALE` → `win_update_properties`, clear flag (`764-767`).
7. If `WIN_FLAGS_FACTOR_CHANGED` → `win_on_factor_change`, clear flag (`771-774`). Comment at `769-770`: must be last, since earlier stages can set it.
8. If `damaged` → `add_damage_from_win` with the now-final geometry (`778-780`).

`win_should_animate` (`src/win.c:1100-1113`): false if `!ps->o.animations`; false if
`wintype_option[window_type].animation == 0` (i.e. explicitly `OPEN_WINDOW_ANIMATION_NONE`
— the *default* is `INVALID` = 14, so this normally passes); false if
`c2_match(animation_blacklist)`.

`win_update_properties` (`src/win.c:429-475`), in order, each guarded by
`win_fetch_and_unset_property_stale`:
`_NET_WM_WINDOW_TYPE` → `win_update_wintype`;
`_NET_WM_WINDOW_OPACITY` → `win_update_opacity_prop` + `assert(state != DESTROYING)` + `win_update_opacity_target`;
`_NET_FRAME_EXTENTS` → `win_update_frame_extents` + `add_damage_from_win`;
`WM_NAME` or `_NET_WM_NAME` → `win_update_name`, and if it returned 1 set `FACTOR_CHANGED`;
`WM_CLASS` → `win_update_class`, set `FACTOR_CHANGED` if changed;
`WM_WINDOW_ROLE` → `win_update_role`, set `FACTOR_CHANGED` if changed;
`_COMPTON_SHADOW` → `win_update_prop_shadow`;
`WM_CLIENT_LEADER` or `WM_TRANSIENT_FOR` → `win_update_leader`.
Finally `win_clear_all_properties_stale` (`474`) zeroes the whole bitmap and clears
`WIN_FLAGS_PROPERTY_STALE` — so any property marked stale but not in this list is dropped.

### 3.11 `win_set_flags` / `win_clear_flags` / `win_check_flags_*` / `win_set_properties_stale`

- `win_set_flags` (`src/win.c:2853-2865`): if `state == WSTATE_DESTROYING`, **return without setting the flag** — silently if `animation_progress != 1.0` ("animation will trigger some of the flags"), with `log_error` otherwise. Else `w->flags |= flags`.
- `win_clear_flags` (`src/win.c:2868-2882`): symmetric; on `DESTROYING` it returns without clearing (silently if `animation_progress != 1.0`, else `log_warn`). Else `w->flags &= ~flags`.
  **Both are complete no-ops on a destroying window in either case** — the `animation_progress` test only decides whether a message is logged. This is why `destroy_win_start` clears its flags *before* setting `state = WSTATE_DESTROYING`.
- `win_check_flags_any` (`2931-2933`): `(flags & f) != 0`. `win_check_flags_all` (`2935-2937`): `(flags & f) == f`.
- `win_set_properties_stale` (`src/win.c:2884-2912`): grows `stale_props` so that every atom id fits (`bits_per_element = 64`), zeroes new words, sets the bits, then `win_set_flags(w, WIN_FLAGS_PROPERTY_STALE)`. Indexed by **raw atom id**, so the array can be large.
- `win_clear_all_properties_stale` (`2914-2917`), `win_fetch_and_unset_property_stale` (`2919-2929`) — test-and-clear a single bit, returning `false` for out-of-range atoms.

### 3.12 `win_process_image_flags` (`src/win.c:783-835`) — the image phase

Called from `refresh_images` (`src/picom.c:1377-1381`), *after* the focus recheck, still inside the grab.
Also called directly from `paint_preprocess` after an animation size change (`src/picom.c:760`).

1. `assert(!win_check_flags_all(w, WIN_FLAGS_MAPPED))` — the map must already have been processed (`784`).
2. If state is `UNMAPPED`, `DESTROYING` or `UNMAPPING` → return (`786-790`).
3. `while (any(IMAGES_STALE) && !all(IMAGE_ERROR))` — executes at most once (`break` at `828`):
   - If no `ps->backend_data` (legacy backend) → `break` (`796-799`).
   - If `PIXMAP_STALE` (`801`): `assert(state != UNMAPPING && != DESTROYING)`; if a pixmap is bound, `win_release_pixmap` **first** ("otherwise breaks NVIDIA driver", `808-811`); then `win_bind_pixmap`.
   - If `SHADOW_STALE` (`815`): release the old shadow if present; if `w->shadow`, `win_bind_shadow` with colour `(0,0,0,ps->o.shadow_opacity)` and `ps->shadow_context`.
4. Clear `WIN_FLAGS_IMAGES_STALE` if any is still set (`832-834`) — note this clears the stale bits even if the backend was absent or binding failed.

### 3.13 `win_bind_pixmap` / `win_release_*` / `win_release_images` / `win_bind_mask` / `win_bind_shadow`

- `win_bind_pixmap` (`src/win.c:335-357`, `static inline`): `assert(!w->win_image)`; `x_new_id`; `xcb_composite_name_window_pixmap_checked(b->c, w->base.id, pixmap)`. On X error → log, `return false` (**the stale flag is still cleared by the caller**, and `PIXMAP_NONE` stays set). Then `b->ops->bind_pixmap(b, pixmap, x_get_visual_info(w->a.visual), /*owned=*/true)`; on failure → `win_set_flags(w, WIN_FLAGS_IMAGE_ERROR)` and `return false`. On success → `win_clear_flags(w, WIN_FLAGS_PIXMAP_NONE)`.
  Note the X pixmap id is **not** stored on the window; ownership is handed to the backend image (`owned = true`), which frees it on `release_image`.
- `win_release_pixmap` (`300-309`): release, `win_image = NULL`, then `w->flags |= WIN_FLAGS_PIXMAP_NONE` written **directly**, bypassing `win_set_flags`, because `w` may be destroying.
- `win_release_oldpixmap` (`310-316`): release `old_win_image` if present, no flag.
- `win_release_shadow` (`317-326`): release, `shadow_image = NULL`, `w->flags |= WIN_FLAGS_SHADOW_NONE` (also bypassing `win_set_flags`).
- `win_release_mask` (`328-333`): release `mask_image` if present.
- `win_release_images` (`401-418`): if not `PIXMAP_NONE` → assert not `PIXMAP_STALE`, release pixmap **and** oldpixmap; if not `SHADOW_NONE` → assert not `SHADOW_STALE`, release shadow; always `win_release_mask`.
- `win_bind_mask` (`359-373`): build the bounding shape in local coords, `ops->make_mask(w->widthb × w->heightb, region)`, then set `IMAGE_PROPERTY_CORNER_RADIUS = w->corner_radius`.
- `win_bind_shadow` (`375-399`): if `corner_radius == 0 && !bounding_shaped`, or the backend has no `shadow_from_mask` → `ops->render_shadow(widthb, heightb, sctx, c)`; else `win_bind_mask` then `ops->shadow_from_mask`. On failure: `win_set_flags(SHADOW_NONE)`, `w->shadow = false`, return false. On success: `win_clear_flags(SHADOW_NONE)`.

### 3.14 `win_recheck_client` (`src/win.c:1539-1568`)

1. `assert(ps->server_grabbed)`.
2. `w->wmwin = false`.
3. `cw = find_client_win(ps, w->base.id)` — recursive, see §6.
4. If nothing found: `cw = w->base.id` and `w->wmwin = !w->a.override_redirect`.
5. If `w->client_win` is set and differs from `cw` → `win_unmark_client(ps, w)`.
6. `win_mark_client(ps, w, cw)` — unconditionally, even if `cw == w->client_win` (so the full property refresh re-runs).

### 3.15 `win_on_win_size_change` (`src/win.c:1385-1403`)

1. `widthb = g.width + 2*g.border_width`; `heightb = g.height + 2*g.border_width`.
2. `shadow_dx = o.shadow_offset_x`, `shadow_dy = o.shadow_offset_y`, `shadow_width = widthb + 2*o.shadow_radius`, `shadow_height = heightb + 2*o.shadow_radius`.
3. `assert(state != UNMAPPED && != DESTROYING && != UNMAPPING)`.
4. `win_set_flags(w, WIN_FLAGS_IMAGES_STALE)` (both pixmap and shadow).
5. `win_release_mask(ps->backend_data, w)`.
6. `ps->pending_updates = true`.
7. `free_paint(ps, &w->shadow_paint)`.

Also called every frame from `paint_preprocess` when the animated size changed (`src/picom.c:752`),
which is why the immediately following code there clears `PIXMAP_STALE` again and calls
`win_process_image_flags` directly (`src/picom.c:754-761`): the animated size change must *not*
cause a pixmap re-fetch (the X pixmap has not changed), only a shadow/mask rebuild.

### 3.16 `win_on_factor_change` (`src/win.c:1356-1380`)

1. `win_update_focused(ps, w)` — **first**, because other rules depend on `focused` (`1360`).
2. If `animation_progress > 0.99999999` **or** (`animation_progress == 0.0` and `ps->animation_time != 0`) → `win_determine_shadow(ps, w)` (`1362-1364`). I.e. shadow is only re-evaluated at animation start or end, never mid-animation.
3. `win_determine_blur_background`.
4. `win_determine_rounded_corners`.
5. `w->mode = win_calc_mode(w)`.
6. `win_update_opacity_rule`.
7. If `a.map_state == VIEWABLE` → `unredir_if_possible_excluded = c2_match(unredir_if_possible_blacklist)`.
8. `fade_excluded = c2_match(fade_blacklist)`.
9. `win_update_opacity_target(ps, w)` — **this is where a focus change turns into a `WSTATE_FADING` transition.**
10. `w->reg_ignore_valid = false`.

`win_update_focused` (`src/win.c:133-156`): `focused_force` wins if set; else
`win_is_focused_raw` (`a.map_state == VIEWABLE && ps->active_win == w`, `src/win.c:2969-2971`),
then forced `true` by any of: `wintype_option[type].focus`,
(`mark_wmwin_focused && wmwin`), (`mark_ovredir_focused && base.id == client_win && !wmwin`),
(`map_state == VIEWABLE && c2_match(focus_blacklist)`); finally forced `true` if
`track_leader && ps->active_leader && win_get_leader(w) == ps->active_leader`.

`win_update_opacity_target` (`src/win.c:2683-2732`) — the fade trigger:

1. `opacity_target_old_local = opacity_target`; `opacity_target = win_calc_opacity_target(...)`.
2. If unchanged → return.
3. `state == MAPPED` → `assert(opacity == old)`; `opacity_target_old = old`; `state = WSTATE_FADING`.
4. `state == MAPPING` and `opacity >= opacity_target` → `map_win_finish(w)` (→ `MAPPED`), `opacity_target_old = fmax(old, opacity)`, `state = WSTATE_FADING`.
5. `state == FADING` and the direction reverses → just update `opacity_target_old = old`.
6. If `!ps->redirected` → `CHECK(!win_skip_fading(ps, w))`.

### 3.17 `win_update_bounding_shape` (`src/win.c:2049-2118`)

1. If Shape exists → `bounding_shaped = win_bounding_shaped(ps, w->base.id)` (a `xcb_shape_query_extents` round-trip, `src/win.c:936-950`).
2. `assert(state != UNMAPPED && != DESTROYING && != UNMAPPING)`.
3. `pixman_region32_clear(&bounding_shape)`; `win_get_region_local` → the full `widthb × heightb` rect at local origin.
4. If `bounding_shaped`: `xcb_shape_get_rectangles(id, SHAPE_SK_BOUNDING)`; on failure keep the rect. Otherwise build a region from the rects, **translate by `+border_width, +border_width`** (X's bounding-shape origin is the inner window; ours is the outer border, `2088-2094`), and intersect into `bounding_shape`.
5. If `bounding_shaped && o.detect_rounded_corners` → `rounded_corners = win_has_rounded_corners(w)`.
6. `win_set_flags(w, WIN_FLAGS_IMAGES_STALE)`; `win_release_mask`; `ps->pending_updates = true`.
7. `free_paint(&w->paint)`; `free_paint(&w->shadow_paint)`.
8. `win_on_factor_change(ps, w)`.

### 3.18 `win_update_monitor` (`src/win.c:2588-2605`) — "win_update_screen"

For each of `nmons` regions, take its extents `e` and test **only the X axis**:
`e->x1 <= mw->g.x && e->x2 >= mw->g.x + mw->widthb` → `randr_monitor = i`, return.
If no monitor matches → `randr_monitor = -1`.

The Y-axis half of the test is commented out at `src/win.c:2591-2592` (done by `44cfa0b`).
Windows are therefore assigned to monitors purely on horizontal fit; a window that spans the
full width of a vertically-stacked monitor pair matches the first one found.

Called from: `configure_win` when geometry changed (`src/event.c:241`),
`win_process_update_flags` (`src/win.c:761`), and `init_animation` when
`randr_monitor == -1` (`src/win.c:481`).

### 3.19 `win_get_region_*` and `win_extents`

- `win_get_region_local` (`src/win.c:224-228`, static): the full `widthb × heightb` rect at local origin `(0,0)`.
- `win_get_region_noframe_local` (`233-247`): inset by `win_calc_frame_extents(w)` — which is `frame_extents` with each side `max`'d against `g.border_width` (`src/win.h:528-535`). Empty region if the result would be non-positive.
- `win_get_region_noframe_local_without_corners` — generated by the `gen_without_corners` macro at `249`; calls the above then `win_region_remove_corners` (`src/win.h:488-504`), which subtracts four `corner_radius × corner_radius` squares.
- `win_get_region_frame_local` (`251-276`): four bands (top/bottom/left/right) of the frame extents, intersected with the `widthb × heightb` rect. `win_get_region_frame_local_by_val` generated at `278`.
- `win_extents` (`src/win.c:2030-2040`): the `g.x, g.y, widthb, heightb` rect, unioned with the shadow rect `(g.x+shadow_dx, g.y+shadow_dy, shadow_width, shadow_height)` when `w->shadow`. **Global** coords. `win_extents_by_val` generated at `2042`.
- `win_get_bounding_shape_global_by_val` (`src/win.h:506-512`): copy of `bounding_shape` translated by `(g.x, g.y)`.
- `win_get_bounding_shape_global_without_corners_by_val` (`src/win.h:514-522`): the same, with corners removed **before** translation.

---

## 4. `src/event.c` — X event handling

### 4.1 Event masks

| Target | Mask | Where |
|---|---|---|
| Root, at `session_init` | `SUBSTRUCTURE_NOTIFY \| EXPOSURE \| STRUCTURE_NOTIFY \| PROPERTY_CHANGE` | `src/picom.c:1674-1680` — set early "to catch all possible root geometry changes" |
| Overlay | `EXPOSURE` only | `src/picom.c:1208-1209` |
| Frame window, in `fill_win` | `determine_evmask(id, WIN_EVMODE_FRAME)` | `src/win.c:1819-1821` |
| Client window, in `win_mark_client` | `determine_evmask(client, WIN_EVMODE_CLIENT)` | `src/win.c:1446-1449` (checked; logs on error) |
| Client window, in `win_unmark_client` | `determine_evmask(client, WIN_EVMODE_UNKNOWN)` | `src/win.c:1498-1500` |
| Any window, on `win_ev_stop` | `0` (and `xcb_shape_select_input(..., 0)`) | `src/win.c:2198-2214` |
| Reparented-away window | `determine_evmask(win, WIN_EVMODE_UNKNOWN)`, plus `PROPERTY_CHANGE` if it has no `WM_STATE` | `src/event.c:352-364` |
| Window that got `WM_STATE` but is not a known toplevel | `determine_evmask(win, WIN_EVMODE_UNKNOWN)` | `src/event.c:476-478` |
| Root, at `session_destroy` | `0` | `src/picom.c:2105-2106` |

`determine_evmask(ps, wid, mode)` — `src/picom.c:294-314`:

- If `mode == WIN_EVMODE_FRAME`, **or** `find_managed_win(wid)` exists and is `VIEWABLE`:
  add `PROPERTY_CHANGE | SUBSTRUCTURE_NOTIFY`; and add `FOCUS_CHANGE` **only if `!ps->o.use_ewmh_active_win`**.
- If `mode == WIN_EVMODE_CLIENT`, **or** `find_toplevel(wid)` exists and is `VIEWABLE`: add `PROPERTY_CHANGE`.
- Return the union.

**Consequence with `use-ewmh-active-win = true` (this config): `FocusIn`/`FocusOut` are never
selected, so `ev_focus_in`/`ev_focus_out` (`src/event.c:173-183`) never run.** Both would only
set `ps->pending_updates = true` anyway. Focus is derived exclusively from
`_NET_ACTIVE_WINDOW` on root → `pending_updates` → `recheck_focus` →
`update_ewmh_active_win` → `win_set_focused` (`src/picom.c:322-346`, `1421-1427`).

There is no `xcb_shape_select_input` on the root, and Damage is per-window
(`xcb_damage_create` in `fill_win`, report level `NON_EMPTY`).

### 4.2 `ev_window` (`src/event.c:77-102`) and `ev_window_type`

`ev_window` maps an event to the window it concerns, used only for logging:

| Event | Field |
|---|---|
| `FocusIn` / `FocusOut` | `->event` |
| `CreateNotify`, `ConfigureNotify`, `DestroyNotify`, `MapNotify`, `UnmapNotify`, `ReparentNotify`, `CirculateNotify`, `Expose`, `PropertyNotify`, `ClientMessage` | `->window` |
| Damage (`ps->damage_event + XCB_DAMAGE_NOTIFY`) | `->drawable` |
| Shape (`ps->shape_event`, when `shape_exists`) | `->affected_window` |
| anything else | `0` |

`ev_name` (`src/event.c:107-143`) is the string version; it masks with `& 0x7f` (so
`SendEvent`-flagged events print the same) while `ev_window` and the dispatch switch do **not**
mask — a synthetic event with the high bit set falls through to `default:` and is dropped.
`ev_focus_mode_name` / `ev_focus_detail_name` (`145-169`) are logging helpers.

### 4.3 `ev_handle` (`src/event.c:668-753`) — dispatch preamble

1. If `(response_type & 0x7f) != KeymapNotify` → `discard_pending(ps, ev->full_sequence)` (drops pending error-ignore records older than this sequence, `src/picom.c:250-263`).
2. `wid = ev_window(...)`, then a `log_debug` (or `log_trace` for Damage).
3. The Xlib `XESetWireToEvent` workaround (`691-707`): if libGL/DRI2 registered a wire-to-event proc for this type, call it with a dummy `XEvent` and a patched `ev->sequence` (set to `LastKnownRequestProcessed & 0xffff`, then restored) so Xlib does not complain about lost sequence numbers. (compton issues #33/#34/#47.)
4. **`queue_redraw(ps)` unconditionally for every event** (`710`).
5. `switch (ev->response_type)` — exact, unmasked:
   `FocusIn`, `FocusOut`, `CreateNotify`, `ConfigureNotify`, `DestroyNotify`, `MapNotify`,
   `UnmapNotify`, `ReparentNotify`, `CirculateNotify`, `Expose`, `PropertyNotify`,
   `SelectionClear`, `0` → `ev_xcb_error`.
   `default:` in order: Shape (if `shape_exists && == ps->shape_event`) → `ev_shape_notify`;
   RandR (if `randr_exists && == ps->randr_event + XCB_RANDR_SCREEN_CHANGE_NOTIFY`) →
   `set_root_flags(ps, ROOT_FLAGS_SCREEN_CHANGE)`; Damage → `ev_damage_notify`.

### 4.4 `ev_create_notify` (`src/event.c:185-189`)

1. If `ev->parent == ps->root` → `add_win_top(ps, ev->window)`.
2. Otherwise ignored entirely.

No X query happens here; `add_win_top` sets `pending_updates`, and `fill_win` does the queries
later inside the grab.

### 4.5 `ev_configure_notify` (`src/event.c:249-257`) → `configure_win` (`src/event.c:192-247`)

`ev_configure_notify`: if `ev->window == ps->root` → `set_root_flags(ps, ROOT_FLAGS_CONFIGURED)`;
else `configure_win(ps, ev)`.

`configure_win`:

1. `w = find_win(ps, ce->window)`; if not found → return (we do not track it).
2. If `!w->managed` → `restack_above(ps, w, ce->above_sibling)` and return.
3. `restack_above(ps, w, ce->above_sibling)` — **restacking happens for every ConfigureNotify, before the geometry comparison** (`206`).
4. Compare against **`pending_g`**, not `g` (comment at `208-210`: there may be several configures in one cycle, or updates while unmapped):
   `position_changed = pending_g.x != ce->x || pending_g.y != ce->y`;
   `size_changed = pending_g.width != ce->width || pending_g.height != ce->height || pending_g.border_width != ce->border_width`.
5. If either changed:
   - `win_set_flags(mw, WIN_FLAGS_FACTOR_CHANGED)`; `ps->pending_updates = true`.
   - If position changed → write `pending_g.x/.y`, set `WIN_FLAGS_POSITION_STALE`.
   - If size changed → write `pending_g.width/.height/.border_width`, set `WIN_FLAGS_SIZE_STALE`.
   - `win_update_monitor(ps->randr_nmonitors, ps->randr_monitor_regs, mw)` (`241`).
6. Unconditionally `mw->a.override_redirect = ce->override_redirect` (`246`) — with the comment that OR cannot actually change post-creation, so no re-match is done.

### 4.6 `ev_destroy_notify` (`src/event.c:259-279`)

1. `w = find_win(ps, ev->window)`; `mw = find_toplevel(ps, ev->window)`.
2. If `mw` exists and `mw->client_win == mw->base.id` → set `mw = NULL` (we only want a *real* separate frame window here); `assert(&mw->base == w)`.
3. `assert(w == NULL || mw == NULL)`.
4. If `w != NULL` → `destroy_win_start(ps, w)` (return value discarded).
5. Else if `mw != NULL` (the destroyed window was someone's client) → `win_unmark_client(ps, mw)`, `win_set_flags(mw, WIN_FLAGS_CLIENT_STALE)`, `ps->pending_updates = true`.
6. Else log "destroy notify from an unknown window".

### 4.7 `ev_map_notify` (`src/event.c:281-306`)

1. If `ps->overlay && ev->window == ps->overlay && !ps->redirected` → unmap the overlay (checked request, logs on error) and return; the overlay is not tracked.
2. `w = find_managed_win(ev->window)`; if none → return (unmanaged and `is_new` windows are handled by `handle_new_windows` instead).
3. `win_set_flags(w, WIN_FLAGS_MAPPED)` — the actual `map_win_start` is deferred to the grab.
4. `ps->pending_updates = true`, with the comment that FocusIn/Out may have been ignored while unmapped, so focus must be rechecked.

### 4.8 `ev_unmap_notify` (`src/event.c:308-313`)

1. `w = find_managed_win(ev->window)`.
2. If found → `unmap_win_start(ps, w)` **immediately**, not deferred.

Note `unmap_win_start` does not set `ps->pending_updates`; the redraw comes from the
unconditional `queue_redraw` in `ev_handle`, and the fade/animation keep the loop alive.

### 4.9 `ev_reparent_notify` (`src/event.c:315-389`)

First, regardless of direction (`318-323`): if `find_toplevel(ev->window)` finds a frame whose
client is this window → `win_unmark_client`, `win_set_flags(CLIENT_STALE)`, `pending_updates = true`.

**Reparented *to* root** (`325-337`):
1. `w = find_win(ev->window)`.
2. If found → `restack_top(ps, w)` (X emits ReparentNotify even for a no-op reparent, so we must not create a duplicate).
3. Else → `add_win_top(ps, ev->window)`.

**Reparented *away from* root** (`338-388`):
1. `w = find_win(ev->window)`; if found → `destroy_win_start(ps, w)`, and if it returned `false` and the window is managed → `CHECK(win_skip_fading(ps, mw))` (i.e. force it to finish and be freed now — no fade-out for a reparent).
2. Reset the event mask to `determine_evmask(win, WIN_EVMODE_UNKNOWN)` "in case something wrong happens" (`352-354`).
3. `if (!wid_has_prop(ps, ev->window, aWM_STATE))` → not a client window; re-set the mask to `determine_evmask(...) | PROPERTY_CHANGE` so we notice if it *gains* `WM_STATE` later (`356-364`).
4. Else (it *is* a client window): `w_real_top = find_managed_window_or_parent(ps, ev->parent)`.
   - If found and `w_real_top->state` is neither `UNMAPPED` nor `UNMAPPING` → `win_set_flags(w_real_top, WIN_FLAGS_CLIENT_STALE)`, `pending_updates = true` (`366-373`).
   - Else, if found but unmapped/unmapping → `win_unmark_client(ps, w_real_top)` so a client recheck is triggered when it maps later (`381`).
   - Else log "parent not found".

### 4.10 `ev_circulate_notify` (`src/event.c:391-402`)

1. `w = find_win(ev->window)`; if none → return.
2. `ev->place == PlaceOnTop` → `restack_top(ps, w)`; else `restack_bottom(ps, w)`.

### 4.11 `ev_expose` (`src/event.c:411-436`) and `expose_root` (`404-409`)

1. Only handled for `ev->window == ps->root` or the overlay.
2. `more = ev->count + 1`; grow `ps->expose_rects` when `n_expose == size_expose` (`crealloc`/`ccalloc` by `size_expose + more`).
3. Append `{x, y, x+width, y+height}`, `n_expose++`.
4. When `ev->count == 0` (last in the series) → `expose_root(ps, expose_rects, n_expose)`, which builds a region and `add_damage`s it; then `n_expose = 0`.

### 4.12 `ev_property_notify` (`src/event.c:438-578`)

At `TRACE` level it first fetches and logs the atom name (`439-452`).

**Root window** (`454-468`) — handled and then `return`, "unconcerned about any other properties on root":
- If `o.use_ewmh_active_win && atom == _NET_ACTIVE_WINDOW` → `ps->pending_updates = true` (the sole focus mechanism in this config).
- Else if `x_is_root_back_pixmap_atom(atoms, atom)` — i.e. `_XROOTPMAP_ID` or `_XSETROOT_ID` (`src/x.c:633-637`, `658-666`) → `root_damaged(ps)`.

**Non-root** (`470-577`) — first `ps->pending_updates = true` unconditionally (`470`), then:

| Atom | Action |
|---|---|
| `WM_STATE` (`472-488`) | If `find_toplevel(ev->window)` is **not** found: reset the window's event mask to `determine_evmask(..., WIN_EVMODE_UNKNOWN)`, then `w_top = find_managed_window_or_parent(ev->window)` and if found `win_set_flags(w_top, WIN_FLAGS_CLIENT_STALE)`. Then **`return`** — no other atom is checked in this call |
| `_NET_WM_WINDOW_TYPE` (`492-497`) | `find_toplevel` → `win_set_property_stale(atom)` |
| `_NET_WM_BYPASS_COMPOSITOR` (`499-502`) | `queue_redraw(ps)` only ("unnecessary until we remove the queue_redraw in ev_handle") — the property itself is re-read on demand by `win_is_bypassing_compositor` (`src/win.c:2951-2963`), never cached |
| `_NET_WM_WINDOW_OPACITY` (`505-510`) | `find_managed_win(w) ?: find_toplevel(w)` → `win_set_property_stale` |
| `_NET_FRAME_EXTENTS` (`513-518`) | `find_toplevel` → `win_set_property_stale` |
| `WM_NAME` or `_NET_WM_NAME` (`521-526`) | `find_toplevel` → `win_set_property_stale` |
| `WM_CLASS` (`529-534`) | `find_toplevel` → `win_set_property_stale` |
| `WM_WINDOW_ROLE` (`537-542`) | `find_toplevel` → `win_set_property_stale` |
| `_COMPTON_SHADOW` (`545-550`) | `find_managed_win` (frame only) → `win_set_property_stale` |
| `WM_TRANSIENT_FOR` (if `o.detect_transient`) or `WM_CLIENT_LEADER` (if `o.detect_client_leader`) (`553-559`) | `find_toplevel` → `win_set_property_stale` |
| anything in `ps->track_atom_lst` (`562-577`) | `find_managed_win ?: find_toplevel` → `win_set_flags(w, WIN_FLAGS_FACTOR_CHANGED)` (not property-stale, since we do not explicitly read it); `break` after the first match |

These are independent `if`s (not `else if`), so one PropertyNotify can mark several things —
except `WM_STATE`, which returns early.

`_NET_WM_STATE` is **not** special-cased. Fullscreen is queried on demand by
`win_is_fullscreen_xcb` (`src/win.c:2829-2850`, reads `_NET_WM_STATE` looking for
`_NET_WM_STATE_FULLSCREEN`, `length` up to 12) from `win_determine_rounded_corners` and
`paint_preprocess` — so a fullscreen transition is only noticed when something else triggers
a factor change or on the next frame's unredirect check.

`ps->track_atom_lst` is populated by `c2_l_postprocess` (`src/c2.c:1013-1044`, reached via
`c2_list_postprocess` at `src/picom.c:1839-1846`) and **only for leaves with
`predef == C2_L_PUNDEFINED`**, i.e. rules that name a raw X property. `picom.conf`'s rules use
builtin predicates (`class_g`, `name`, `focused`), which keep `tgtatom == 0`, so the list is
empty in this configuration and the loop at `src/event.c:562` never matches.

### 4.13 `ev_damage_notify` (`src/event.c:619-633`) → `repair_win` (`src/event.c:580-617`)

`ev_damage_notify`: `w = find_managed_win(de->drawable)`; if none → return; else `repair_win`.
(The root-damage branch is commented out at `620-624`.)

`repair_win`:

1. `assert(win_is_mapped_in_x(w))`.
2. If `!w->ever_damaged`: `parts = win_extents(w)` (the whole window) and
   `xcb_damage_subtract(w->damage, XCB_NONE, XCB_NONE)` — throw the server region away.
3. Else: `xcb_damage_subtract(w->damage, XCB_NONE, ps->damaged_region)` into the cached xfixes
   region, `x_fetch_region` it into `parts`, then translate by
   `(g.x + g.border_width, g.y + g.border_width)` — X reports damage in *inner*-window coords.
   Both subtracts go through `set_ignore_cookie` (errors expected if the window died).
4. `ever_damaged = true; pixmap_damaged = true`.
5. If `!ps->redirected` → fini and return (a full repaint happens on redirection anyway).
6. If `w->reg_ignore && win_is_region_ignore_valid(ps, w)` → subtract `reg_ignore` from `parts`.
7. `add_damage(ps, &parts)`.

### 4.14 `ev_shape_notify` (`src/event.c:635-657`)

1. `w = find_managed_win(ev->affected_window)`; return if none or `a.map_state == UNMAPPED`.
2. If **neither** `SIZE_STALE` nor `POSITION_STALE` is already set → damage the *old* bounding shape via `win_get_bounding_shape_global_by_val` + `add_damage` (`648-652`). (Skipped when a geometry change is already pending, because that path damages the old extents itself.)
3. `w->reg_ignore_valid = false`.
4. `win_set_flags(w, WIN_FLAGS_SIZE_STALE)`; `ps->pending_updates = true`.

Step 3 is exactly the condition `win_process_update_flags` checks before grabbing
`old_win_image` (`src/win.c:730`), which is why an early ShapeNotify suppresses the
cross-fade snapshot for that window.

### 4.15 `ev_focus_in` / `ev_focus_out` (`src/event.c:173-183`)

Both log the mode/detail and set `ps->pending_updates = true`. Nothing else.
**Unreachable with `use-ewmh-active-win = true`** — see §4.1.

### 4.16 `ev_selection_clear` (`src/event.c:659-666`)

The only selection we own is `_NET_WM_CM_Sn`; losing it means another compositor took over →
`log_fatal` + `quit(ps)` (which sets `ps->quit` and `ev_break(EVBREAK_ALL)`, `src/picom.c:104-107`).

### 4.17 RandR screen change

Handled inline in `ev_handle`'s `default:` (`src/event.c:743-747`):
`set_root_flags(ps, ROOT_FLAGS_SCREEN_CHANGE)`.

`handle_root_flags` (`src/picom.c:569-579`), called from `handle_pending_updates`
**before** `refresh_windows`:
- `ROOT_FLAGS_SCREEN_CHANGE` → `x_update_randr_monitors(ps)`, clear the bit.
- `ROOT_FLAGS_CONFIGURED` → `configure_root(ps)`, clear the bit.

`x_update_randr_monitors` (`src/x.c:792-816`):
1. `x_free_randr_info(ps)`.
2. **Return early if `!ps->o.animations || !ps->randr_exists`** (this is the `debloat`-era form; `44cfa0b` had `!(crop_shadow_to_monitor || animations)`).
3. `xcb_randr_get_monitors(root, /*get_active=*/true)`; `randr_nmonitors = monitors_length`; `randr_monitor_regs = ccalloc(n, region_t)`; each entry `pixman_region32_init_rect(mi->x, mi->y, mi->width, mi->height)`.

> ⚠ **Latent bug — decide before porting.** There is **no `xcb_randr_select_input` anywhere in
> the tree** (exhaustive grep: the only references to RandR events are `src/event.c:744`,
> `src/picom.h:29`, `src/picom.c:570-572`). Therefore `XCB_RANDR_SCREEN_CHANGE_NOTIFY` is never
> delivered, `ROOT_FLAGS_SCREEN_CHANGE` never fires, and `x_update_randr_monitors` effectively
> runs **once**, at `src/picom.c:1980` in `session_init`. Monitor geometry is frozen at startup;
> hot-plug and layout changes are not picked up (an animation started on a monitor that no
> longer exists will index into the stale array — note `init_animation` indexes
> `ps->randr_monitor_regs[w->randr_monitor]` at `src/win.c:483`/`489` with no bounds check,
> though `x_free_randr_info` sets `randr_nmonitors = 0` and `win_update_monitor` would then
> return `-1`). A 1:1 rewrite should reproduce the frozen-at-startup behavior; a *fixed*
> rewrite should add `xcb_randr_select_input(root, SCREEN_CHANGE_NOTIFY_MASK)`. Owner's call.

`configure_root` (`src/picom.c:494-567`), for `ROOT_FLAGS_CONFIGURED`:
1. `XCB_AWAIT(xcb_get_geometry, root)`; abort on failure.
2. If redirected: `has_root_change = backend_data->ops->root_change != NULL`; if not, `destroy_backend(ps)`; `free_paint(&ps->tgt_buffer)`.
3. `root_width/root_height` updated; `rebuild_screen_reg(ps)`.
4. Invalidate the topmost managed window's `reg_ignore` (`rc_region_unref` + `reg_ignore_valid = false`) — which invalidates everything below it.
5. If redirected: clear every `damage_ring[i]` and reset `ps->damage = damage_ring + ndamage - 1`; then either `ops->root_change(...)` or a full `initialize_backend` (which sets `IMAGES_STALE` on every window, `src/picom.c:464-476`) plus `root_damaged(ps)` to re-acquire the root pixmap; finally `force_repaint(ps)`.

---

## 5. Stacking

`ps->window_stack` (`src/common.h:284`) is a `struct list_node` **sentinel**; the list is
circular and doubly linked (`src/list.h:18-20`). `window_stack.next` is the **topmost** window;
following `.next` walks **downward**. `struct win::stack_neighbour` (`src/win.h:82`) is the node.
`ps->windows` (`src/common.h:282`) is the uthash index keyed by XID.

Iteration helpers: `win_stack_foreach_managed` / `_safe` (`src/win.h:33-38`) walk
`window_stack` top-to-bottom, skipping unmanaged entries.
`win_stack_find_next_managed(ps, node)` (`src/win.c:2974-2984`) returns the first **managed**
window below `node`, or `NULL`.

`struct window_stack_entry` (`src/win.h:56-65`) is declared but unused in this tree.

`restack_win(ps, w, next)` — `src/win.c:2327-2365`, static:
1. If managed: `w->reg_ignore_valid = false` and `rc_region_unref(&w->reg_ignore)` (invalidates everything below the **new** position); then `next_w = win_stack_find_next_managed(&w->stack_neighbour)` and invalidate *its* `reg_ignore` too (everything below the **old** position).
2. `list_move_before(&w->stack_neighbour, next)` — so `w` ends up **above** `next`.
3. If managed → `add_damage_from_win(ps, w)`.

`restack_above(ps, w, below)` — `src/win.c:2368-2396`:
1. `old_below` = the id of the next entry, or `XCB_NONE` if `w` is last.
2. If `old_below == below` → nothing to do.
3. `below == 0` → `new_next = &ps->window_stack` (the sentinel), i.e. move to the very bottom. Else `HASH_FIND_INT(ps->windows, &below)`; if not found → `log_error("Failed to found new below window")` and **return without restacking**.
4. `restack_win(ps, w, new_next)`.

`restack_bottom(ps, w)` — `src/win.c:2398-2400`: `restack_above(ps, w, 0)`.

`restack_top(ps, w)` — `src/win.c:2402-2409`: early-return if already `ps->window_stack.next`;
else `restack_win(ps, w, ps->window_stack.next)`.

### 5.1 How `paint_preprocess` builds the paint list

`paint_preprocess` (`src/picom.c:581-994`) has two loops.

**Loop 1** (`609-808`, `win_stack_foreach_managed_safe`, top→bottom): per window, capture
`mode_old`, `was_painted`, `opacity_old`; step the animation if
`o.animations && !isnan(animation_progress) && animation_progress <= 0.999999999 &&
wintype_option[type].animation != 0 && win_is_mapped_in_x(w)` (`616-619`); then `run_fade`
(sets `*fade_running`); damage the window if `was_painted && opacity != opacity_old`; then
`win_check_fade_finished` (and `continue` if it freed the window); then
`w->mode = win_calc_mode(w)` and, if `was_painted && mode != mode_old`,
`reg_ignore_valid = false`.
After the loop, `ps->animation_time = now` (`810-811` — note the condition is
`if (animation_running)` on the *pointer*, always true).

**Loop 2** (`814-958`, `win_stack_foreach_managed`, top→bottom) builds the list:

1. `last_reg_ignore = rc_region_new()` (empty); `is_highest = true`; `reg_ignore_valid = true`.
2. Per window: if the running `reg_ignore_valid` is false, `rc_region_unref(&w->reg_ignore)`.
3. `to_paint = false` if any of: `state == UNMAPPED`; `!ever_damaged && state != UNMAPPING && state != DESTROYING`; fully off-screen (`g.x + g.width < 1 || g.y + g.height < 1 || g.x >= root_width || g.y >= root_height`); `opacity * MAX_ALPHA < 1 && !blur_background`; `flags & WIN_FLAGS_IMAGE_ERROR` (`836-867`).
4. If `to_paint != was_painted` → `reg_ignore_valid = false` and `add_damage_from_win` (`873-876`).
5. If `!to_paint` → `goto skip_window`.
6. `shadow_opacity = o.shadow_opacity * opacity`.
7. If `!w->reg_ignore` → `w->reg_ignore = rc_region_ref(last_reg_ignore)`.
8. If `mode != WMODE_TRANS`: build `tmp` = (`WMODE_SOLID` → `win_get_bounding_shape_global_without_corners_by_val`; `WMODE_FRAME_TRANS` → `win_get_region_noframe_local_without_corners` ∩ `bounding_shape`, translated to global), union with `last_reg_ignore`, and make that the new `last_reg_ignore` (`895-911`).
9. Unredirect decisions (`918-934`) — `is_highest && mode == SOLID && win_is_fullscreen && !unredir_if_possible_excluded`, or `win_is_bypassing_compositor && !unredir_if_possible_excluded`.
10. **`w->prev_trans = bottom; w->stacking_rank = bottom ? bottom->stacking_rank + 1 : 0; bottom = w;`** (`936-942`). Since the walk is top→bottom, `prev_trans` points to the window **above** ("next higher window to paint", `src/win.h:124`) and `stacking_rank` counts windows above (0 = topmost to-paint).
11. `is_highest = false` unless (`wintype_option[type].redir_ignore && !ps->redirected`).
12. `skip_window:` `reg_ignore_valid = reg_ignore_valid && w->reg_ignore_valid; w->reg_ignore_valid = true;` then `w->to_paint = to_paint`.
13. Returns `bottom` = the **lowest** to-paint window.

`paint_all_new` then walks `for (auto w = t; w; w = w->prev_trans)` (`src/backend/backend.c:239`),
i.e. **bottom → top**. Getting this direction wrong inverts the whole composite.

`win_is_region_ignore_valid(ps, w)` (`src/win.c:2183-2193`): walks the stack from the top,
returns false if any window above `w` has `reg_ignore_valid == false`.

### 5.2 `ps->pending_updates`

`bool pending_updates : 1` (`src/common.h:269`) means "there is work that requires the X
critical section". Set by: `add_win` (`src/win.c:1614`), `set_root_flags` (`src/picom.c:101`),
`initialize_backend` (`src/picom.c:475`), `win_set_shadow` (`src/win.c:1193`),
`win_on_win_size_change` (`src/win.c:1401`), `win_update_bounding_shape` (`src/win.c:2112`),
`ev_map_notify`, `ev_destroy_notify`, `ev_reparent_notify`, `ev_property_notify`,
`ev_shape_notify`, `configure_win`, and `session_init` (`src/picom.c:2073`).

`handle_pending_updates` (`src/picom.c:1393-1443`) — **the critical section, order is
load-bearing**:

1. `xcb_grab_server` (fatal + `quit` on failure); `ps->server_grabbed = true`.
2. `handle_queued_x_events` — drain everything already in the xcb queue so our state is current.
3. `handle_new_windows` → `fill_win` for every `is_new` window (§3.1).
4. `handle_root_flags` — **must precede `refresh_windows`**, because `configure_root` can release images and mark them stale (comment at `1412-1414`).
5. `refresh_windows` → `win_process_update_flags` for every managed window (this is where maps happen).
6. Focus recheck: `xcb_get_input_focus`; if `!ps->active_win` or the reply's focus differs from `active_win->base.id` → `recheck_focus(ps)` (which, with `use_ewmh_active_win`, reads `_NET_ACTIVE_WINDOW` instead).
7. `refresh_images` → `win_process_image_flags` for every managed window.
8. `xcb_ungrab_server`; `server_grabbed = false`; `pending_updates = false`.

Called once at the top of `draw_callback_impl` (`src/picom.c:1446`), which is driven by an
`ev_idle` armed by `queue_redraw` (`src/picom.c:155-160`), plus the fade and animation timers
(`src/picom.c:1383-1391`, `1484-1496`).

---

## 6. Client window tracking

`find_client_win(ps, w)` — `src/win.c:1506-1531`, recursive and **synchronous**:
1. If `wid_has_prop(ps, w, aWM_STATE)` → return `w`.
2. `xcb_query_tree(w)`; on failure return 0.
3. For each child in order, recurse; return the first non-zero result.
4. Free the reply, return.

So "the client" is the first window in a depth-first, child-order traversal of the frame's
subtree that carries `WM_STATE`. There is no depth limit.

`win_recheck_client` — see §3.14. Always runs `win_mark_client`, even when the client is
unchanged, so every recheck re-reads every client property.

`win_mark_client(ps, w, client)` — `src/win.c:1437-1482`:
1. `w->client_win = client`.
2. **If `a.map_state != VIEWABLE` → return here** (the rest is redone on map).
3. Set the client's event mask to `determine_evmask(client, WIN_EVMODE_CLIENT)` = `PROPERTY_CHANGE` (checked; logs `"Failed to change event mask of window"` on error).
4. `win_update_wintype(ps, w)`.
5. `win_update_frame_extents(ps, w, client)`.
6. If `ps->o.track_leader` → `win_update_leader(ps, w)`.
7. `win_update_name`, `win_update_class`, `win_update_role`.
8. `win_on_factor_change(ps, w)`.
9. `xcb_get_window_attributes(client)` → `client_pictfmt = x_get_pictform_for_visual(r->visual)`; on failure logs and returns (leaving `client_pictfmt` stale).

`win_unmark_client(ps, w)` — `src/win.c:1490-1501`: `client_win = XCB_NONE`, then reset the
*old* client's event mask to `determine_evmask(client, WIN_EVMODE_UNKNOWN)`. Note it captures
`client` before clearing, and `determine_evmask` with `WIN_EVMODE_UNKNOWN` will re-derive a
mask from `find_managed_win`/`find_toplevel` — which, since `client_win` was just cleared,
usually yields `0` unless the window is itself a managed frame.

`find_toplevel(ps, id)` — `src/win.c:2768-2786`: linear `HASH_ITER2` over `ps->windows`
looking for a managed window with `client_win == id`.

`find_managed_window_or_parent(ps, wid)` — `src/win.c:2795-2822`: walk up via `xcb_query_tree`
until `wid` is 0, is the root, or is found in `ps->windows`; then return it if managed.

`win_update_wintype` (`src/win.c:1408-1428`): `wid_get_prop_wintype(client_win)` reads
`_NET_WM_WINDOW_TYPE` (up to 32 atoms) and matches against `ps->atoms_wintypes[1..NUM_WINTYPES)`,
returning the **first** wintype found in the property's order (`src/win.c:952-968`).
If `UNKNOWN`: `override_redirect || !wid_has_prop(client_win, WM_TRANSIENT_FOR)` → `NORMAL`,
else `DIALOG`. If the type changed → `win_on_factor_change`.

### 6.1 Leader / `detect_client_leader` interplay

`win_update_leader` (`src/win.c:1886-1904`):
1. `leader = XCB_NONE`.
2. If `o.detect_transient && !leader` → `wid_get_prop_window(client_win, WM_TRANSIENT_FOR)`.
3. If `o.detect_client_leader && !leader` → `wid_get_prop_window(client_win, WM_CLIENT_LEADER)`.
   So `WM_TRANSIENT_FOR` **wins** when both are enabled (as in `picom.conf`).
4. `win_set_leader(ps, w, leader)`.

`win_set_leader` (`src/win.c:1857-1881`): if the leader changed — remember the old resolved
leader, store the new raw one, `clear_cache_win_leaders(ps)` (zeroes `cache_leader` on **every**
managed window, `src/win.c:102-106`, "to deal with the case when a child window gets mapped
before parent"), resolve the new leader; if `win_is_focused_raw(w)` and the resolved leader
changed → `ps->active_leader = cache_leader` and `group_on_factor_change` on both old and new;
finally `win_on_factor_change(ps, w)`.

`win_get_leader_raw` (`src/win.c:1909-1931`): if `cache_leader` is unset and
(`client_win || leader`): `cache_leader = leader ?: client_win`; if that differs from
`client_win` and resolves to a known toplevel, recurse (bailing out to `XCB_NONE` past
`WIN_GET_LEADER_MAX_RECURSION = 20`, `src/win.c:49`).

`group_on_factor_change` (`src/win.c:163-178`) and `group_is_focused` (`src/win.c:202-219`)
iterate the whole hash comparing resolved leaders.

`win_on_focus_change` (`src/win.c:1975-1999`) maintains `ps->active_leader` when
`o.track_leader`; `win_set_focused` (`src/win.c:2004-2022`) is the entry point: returns early
if the window is not `VIEWABLE` or already `win_is_focused_raw`; otherwise swaps
`ps->active_win` and runs `win_on_focus_change` on both the old and the new window.

### 6.2 Note on `win_update_opacity_prop` (`src/win.c:2123-2140`)

Order: read `_NET_WM_WINDOW_OPACITY` from the **frame** (`base.id`); if present, done.
Then `if (o.detect_client_opacity && client_win && base.id == client_win) return;`
Then read it from `client_win`.

This is inverted relative to upstream picom (which returns early when `!detect_client_opacity`).
As written here, with `detect-client-opacity = false` the client property would still be read.
With `detect-client-opacity = true` (this config) it behaves as expected: the client property is
read whenever there is a *separate* client window. Flagged for the opacity note; recorded here
because this function runs from `win_update_properties`.

---

## 7. Damage

### 7.1 The damage ring

`ps->damage_ring` is an array of `ps->ndamage` regions; `ps->damage` points at the **current**
accumulation slot (`src/common.h:244-250`).

- Allocated in `redirect_start` (`src/picom.c:1270-1279`): `ndamage = backend_data->ops->max_buffer_age` (or `maximum_buffer_age(ps)` for legacy); `damage = damage_ring + ndamage - 1`.
- Freed in `unredirect` (`src/picom.c:1314-1320`): `ndamage = 0`, `damage_ring = damage = NULL`.
- Advanced at the end of each paint: `ps->damage--`, wrapping to `damage_ring + ndamage - 1`, then `pixman_region32_clear(ps->damage)` (`src/backend/backend.c:460-464`, and the legacy path `src/render.c:812-816`).
- Consumed by `get_damage(ps, all_damage)` (`src/backend/backend.c:27-49`): if `buffer_age == -1` or `> ndamage` → the whole `screen_reg`; else union slots `(damage - ring + i) % ndamage` for `i < buffer_age`, intersected with `screen_reg`. Because the head walks *backwards*, increasing `i` reaches successively older frames.

`add_damage(ps, region)` (`src/picom.c:171-183`): **returns immediately if `!ps->redirected`**
or `region == NULL`; else `pixman_region32_union(ps->damage, ps->damage, region)`.

`add_damage_from_win(ps, w)` (`src/win.c:286-297`): `win_extents(w)` → `add_damage`. The TODO
notes it should use the bounding shape for shaped windows to avoid excessive damage.

`force_repaint(ps)` (`src/picom.c:1052-1056`): `queue_redraw` + `add_damage(&ps->screen_reg)`.

`ps->damaged_region` (`src/common.h:244`) is a single cached xfixes region id, created in
`session_init` (`src/picom.c:1751-1752`) and reused by every `repair_win` to avoid allocating
one per damage event (workaround for picom#301).

### 7.2 How animated geometry contributes damage

There is no separate "old rect" state. `w->g` **is** the animated rect (integers, rounded from
the doubles), and `w->pending_g` is the X-truth destination. Damage is produced by damaging
before and after each mutation of `w->g`:

- `paint_preprocess`, per animation step (`src/picom.c:702-766`): snapshot `old_g = w->g`; compute the new rounded rect; `position_changed`/`size_changed`/`geometry_changed`; **if `was_painted && geometry_changed` → `add_damage_from_win(ps, w)` with the OLD geometry** (`716-717`); then write `w->g`; if `size_changed` → `win_on_win_size_change`, rebuild `bounding_shape` as a plain rect, `win_clear_flags(PIXMAP_STALE)`, `win_process_image_flags` (`751-761`); **then if `was_painted && geometry_changed` → `add_damage_from_win` again with the NEW geometry and `reg_ignore_valid = false`** (`763-766`). So the damage covers the union of old and new rects.
- `win_process_update_flags`, at animation start: `add_damage_from_win` before touching `g` (`src/win.c:672`), and again at the end when `damaged` (`src/win.c:778-780`).
- `restack_win` → `add_damage_from_win` (`src/win.c:2352`).
- `paint_preprocess` loop 1: damage on opacity change (`src/picom.c:790-792`); loop 2: damage on `to_paint` change (`src/picom.c:873-876`).
- `ev_shape_notify`: damages the *old* global bounding shape (`src/event.c:648-652`).
- `win_set_shadow` (`src/win.c:1168-1183`): damages the new extents when a shadow appears, the old extents when it disappears.
- `win_set_blur_background` (`src/win.c:1271-1282`) and `win_update_properties`'s frame-extents branch (`src/win.c:443`) also call `add_damage_from_win`.

The animation cross-fade itself does not add damage: `w->animation_progress` changing does not
by itself dirty anything, but `geometry_changed` is true on essentially every step of a spring
animation, so the whole animated rect is redamaged each frame anyway.

### 7.3 `reg_ignore`

There is no `rebuild_reg_ignore` function. `reg_ignore` is produced entirely by loop 2 of
`paint_preprocess` (§5.1 steps 7–8): walking top→bottom, `last_reg_ignore` accumulates the union
of the opaque regions of all windows above, and each window takes a *reference* to the current
`last_reg_ignore` (only if `w->reg_ignore == NULL`).

Invalidation (`reg_ignore_valid = false` and/or `rc_region_unref(&reg_ignore)`) happens in:
`fill_win`'s template (`src/win.c:1666`), `restack_win` (both positions, `src/win.c:2336-2345`),
`win_on_factor_change` (`src/win.c:1379`), `unmap_win_finish` (`src/win.c:2219`),
`destroy_win_finish` (the window below, `src/win.c:2290-2293`),
`win_update_frame_extents` when the extents changed (`src/win.c:2172-2174`),
`ev_shape_notify` (`src/event.c:653`), `configure_root` (top window, `src/picom.c:526-531`),
and in `paint_preprocess` on `mode` change (`src/picom.c:805-807`), `to_paint` change
(`src/picom.c:874`) and animated geometry change (`src/picom.c:765`).

Consumers: `repair_win` subtracts it from incoming damage when
`win_is_region_ignore_valid` (`src/event.c:611-613`); `paint_all_new` uses it as
`reg_visible = screen_reg \ w->reg_ignore` per window, and `t->reg_ignore` to limit the
wallpaper paint (`src/backend/backend.c:215-219`, `240`).

---

## 8. Pixmap handling and the root background

### 8.1 Window pixmaps

Binding: `win_bind_pixmap` (§3.13) — `x_new_id(b->c)` then
`xcb_composite_name_window_pixmap_checked(b->c, w->base.id, pixmap)`, then
`ops->bind_pixmap(..., owned = true)`. The XID is not retained by the window; the backend image
owns it.

A pixmap is (re-)fetched exactly when `WIN_FLAGS_PIXMAP_STALE` is processed by
`win_process_image_flags`. `PIXMAP_STALE` is set by:

1. `map_win_start` (`src/win.c:2673`) — every map.
2. `win_on_win_size_change` (`src/win.c:1399`, via `WIN_FLAGS_IMAGES_STALE`) — any size/border change.
3. `win_update_bounding_shape` (`src/win.c:2110`, via `IMAGES_STALE`) — any shape change.
4. `initialize_backend` (`src/picom.c:474`, via `IMAGES_STALE`) — after `redirect_start` or a root change, for every window in the hash.

Explicitly **not** a re-fetch trigger: an animated size change. `paint_preprocess` calls
`win_on_win_size_change` (which sets `IMAGES_STALE`) and then immediately
`win_clear_flags(w, WIN_FLAGS_PIXMAP_STALE)` before `win_process_image_flags`
(`src/picom.c:752-761`), so only the shadow/mask are rebuilt — the X pixmap has not changed.

Release: `win_release_pixmap` sets `WIN_FLAGS_PIXMAP_NONE` by writing `w->flags` directly
(bypassing `win_set_flags`, because the window may be `DESTROYING`). `unmap_win_finish` releases
the pixmap and `old_win_image` but **keeps the shadow**; `destroy_win_finish` releases the shadow
and mask; `win_release_images` releases everything and is the entry point used by
`destroy_backend` (`src/picom.c:401`).

### 8.2 The error path

`WIN_FLAGS_IMAGE_ERROR` (the task's "PIXMAP_ERROR") is set only by `win_bind_pixmap` when
`ops->bind_pixmap` returns NULL (`src/win.c:351`) and by `win_bind_shadow`'s failure path
(which sets `SHADOW_NONE`, not `IMAGE_ERROR`). Effects:

- `win_process_image_flags`'s loop condition excludes windows with `IMAGE_ERROR`, so no retry happens while it is set (`src/win.c:793-794`).
- `paint_preprocess` sets `to_paint = false` for such a window (`src/picom.c:862-867`), and `paint_all_new` asserts it is clear for every window in the paint list (`src/backend/backend.c:241`).
- It is cleared **only** in `unmap_win_finish` (`src/win.c:2247`), "try again at binding images when the window is mapped next time". So a bind failure sidelines the window until it is unmapped and remapped.

If `xcb_composite_name_window_pixmap` itself fails (X error), `win_bind_pixmap` returns false
*without* setting `IMAGE_ERROR`; `PIXMAP_NONE` stays set and the caller still clears
`PIXMAP_STALE` (`src/win.c:832-834`), so the window has no image but is not flagged as errored —
`paint_all_new` would then hit `assert(!(w->flags & WIN_FLAGS_PIXMAP_NONE))`
(`src/backend/backend.c:243`) if the window were selected for painting. In practice
`ever_damaged`/opacity gating usually keeps it out.

### 8.3 Root background

New backend (`paint_all_new`, `src/backend/backend.c:225-232`): if `ps->root_image` exists,
compose it at `(0,0)` scaled to `root_width × root_height`; **otherwise
`ops->fill(ps->backend_data, (struct color){0, 0, 0, 1}, &reg_paint)` — an opaque black fill
under all windows.** So yes: something is always drawn beneath every window, either the
wallpaper or black.

`ps->root_image` is managed by `root_damaged(ps)` (`src/picom.c:996-1026`):
1. If `root_tile_paint.pixmap` → `free_root_tile(ps)` (legacy path).
2. If `!ps->redirected` → return.
3. If a backend exists: release any existing `root_image`; `x_get_root_back_pixmap(c, root, atoms)`; if non-`XCB_NONE`, `ops->bind_pixmap(..., owned = false)` and set `IMAGE_PROPERTY_EFFECTIVE_SIZE = {root_width, root_height}`; log an error if the bind fails.
4. `force_repaint(ps)`.

`root_damaged` is called from: `redirect_start` (`src/picom.c:1291`), `configure_root`'s
reinit path (`src/picom.c:562`), and `ev_property_notify` when
`x_is_root_back_pixmap_atom(atom)` (`src/event.c:461-463`).

`x_get_root_back_pixmap` (`src/x.c:639-656`) tries `_XROOTPMAP_ID` then `_XSETROOT_ID`
(the list is `background_props_str[]` at `src/x.c:633-637`), reading one `XCB_ATOM_PIXMAP`
value, and returns the first hit. `x_is_root_back_pixmap_atom` (`src/x.c:658-666`) tests an
atom against the same list.

Legacy XRender/GLX path only (`ps->o.legacy_backends`): `get_root_tile`
(`src/render.c:438-495`) validates the root pixmap and, if there is none, creates a **1×1
pixmap filled with `0x8080` grey, alpha `0xffff`** and a `repeat`ing Picture; `root_tile_fill`
records that we own it. `paint_root` (`src/render.c:499-509`) paints it over `reg_paint`;
`free_root_tile` (`src/render.c:975-988`) tears it down. With `backend = "glx"` +
`experimental-backends = true` this code is unreachable — the new backend's black `fill` is
the fallback.

---

## 9. Commit archaeology

### `893a4e8` — "fix opening of transient windows"

One line in `fill_win`'s template: `.animation_progress = 0.0` → **`1.0`** (`src/win.c:1664`).

- **Bug:** a freshly created window started life claiming to be *mid-animation* (progress 0). `paint_preprocess`'s gate is `animation_progress <= 0.999999999` (`src/picom.c:617`), so the spring was stepped immediately, toward zero-initialized `animation_dest_*` (i.e. centre `(0,0)`, size `0×0`), with `animation_inv_og_distance = NAN`. Transient windows — which in this fork means *every* non-`WINTYPE_NORMAL` window, see §3.3 — showed it most, because they are often mapped without a preceding configure.
- **Now:** `1.0` means "no animation in progress"; stepping is skipped until something sets `animation_progress = 0.0`, which only `win_process_update_flags` (`src/win.c:744`) and `unmap_win_start` (`src/win.c:2530`) do.
- Also relevant: `render.c`/`backend.c` treat `0 < animation_progress < 1` as "animating" and cross-fade `old_win_image` (`src/backend/backend.c:414`); with `progress == 0.0` at birth there is no `old_win_image` yet, so the `else` branch at `src/backend/backend.c:446-450` ran with `additional_alpha = 1.0`.
- **Rewrite must preserve:** the "no animation" sentinel is `animation_progress == 1.0` (with `NAN` as a second disable value, `src/picom.c:617`), and new windows are born in that state. Do not use `0.0` as an "unset" default anywhere.

### `9aa681a` — "force resetting state of new windows"

One line added at the top of `map_win_start`: `w->dwm_mask = 0` (`src/win.c:2611`).

- **Bug:** `unmap_win_start` does `w->dwm_mask |= ANIM_UNMAP` (`src/win.c:2478`) and nothing cleared it on the unmap→map path when `unmap_win_finish` / `win_skip_fading` ran. `win_process_update_flags`'s `CLEAR_MASK(w->dwm_mask)` (`src/win.c:711`) only runs inside the `win_should_animate` branch, and `unmap_win_start`'s assignment at `src/win.c:2516` also only runs under its own condition.
- **Now:** every map starts with an empty intent mask, so `init_animation` writes the **current** animation fields (`src/win.c:501-502`) rather than being redirected into the `animation_dest_*` slots by the `ANIM_UNMAP` check at `src/win.c:519-522`.
- **Symptom fixed:** a window that had been unmapped and then remapped would set up its *destination* rect as a zoomed-out point and leave the *current* rect at the destination — i.e. animate outward/backwards, or not appear at all.
- **Rewrite must preserve:** `dwm_mask` is strictly one-shot per transition. Clear it at the start of the map path (`map_win_start`), assign (not OR) it in the unmap-animation setup, and clear it again after `init_animation` in the update-flags path.

### `d6197fa` — "dirty experimental patch" (the big `win.c` change)

- Added `is_transient()` (`src/win.c:180-186`) and made the transient check an **`if/else` against the tag/unmap selection** in `init_animation` (`src/win.c:504-517`): previously transient-ness was checked *before* the dwm-mask branches and could be overridden by them; now a transient window never uses `animation_for_next_tag` or `animation_for_unmap_window`. The `ANIM_UNMAP` **pointer redirect** at `src/win.c:519-522` still applies, so an unmapping transient writes `animation_for_transient_window`'s shape into `animation_dest_*`.
- **Deleted the entire `ANIM_PREV_TAG` branch** (which was the only setter of `ANIM_FADE` and `ANIM_SPECIAL_MINIMIZE`, and the only user of `enable_fading_prev_tag` / `animation_for_prev_tag`), and removed the `goto revert` label. Consequence: `src/win.c:593`, `610`, `620`, `1053` and half of `src/picom.c:738` are now dead (§2.5).
- **Replaced the tag-change heuristic.** Before: `pending_g.y < 0 && g.y > 0 && |Δy| >= height` → `PREV_TAG`; the mirror image → `NEXT_TAG`. After (`src/win.c:680-682`): `!was_visible && g == pending_g` (all four of x, y, width, height) → `dwm_mask |= ANIM_NEXT_TAG`. So "tag change" now means "a window became visible at exactly the geometry it already had", which is what a workspace switch looks like after `unmap_win_finish` left `g` untouched.
- Changed `SLIDE_IN` to write `animation_center_x`/`animation_w`/`animation_h` directly and only `*anim_y` through the pointer (`src/win.c:568-573`), and `SLIDE_IN_CENTER`'s start y from `g.y + height*0.5` to `g.y - height*0.4` (`src/win.c:576`).
- **Rewrite must preserve:** (a) the transient check short-circuits the tag/unmap animation choice but *not* the `ANIM_UNMAP` destination redirect; (b) `ANIM_PREV_TAG`/`ANIM_SPECIAL_MINIMIZE`/`ANIM_FADE` are unreachable — do not port their branches, and do not "helpfully" wire them up; (c) the `!was_visible && g == pending_g` test is the tag detector, and it depends on `unmap_win_finish` **not** resetting `g`.

### `1c7466c` — "pos fix"

- Fixed the monitor-centre arithmetic in `init_animation` back to `(x2 + x1) / 2, (y2 + y1) / 2` for both branches (`src/win.c:484`, `490`). `44cfa0b` had left them as `(x2 - x1) / 2` (a *width*/2, not a centre).
- **Bug:** on a non-primary monitor (x1 > 0), `MINIMIZE`, `FLYIN`, `SLIDE_IN_CENTER` and `SLIDE_OUT_CENTER` animated toward a point offset by half the monitor width from the correct centre.
- **Rewrite must preserve:** the monitor centre is the **midpoint of the extents** in global coordinates, computed per-call in `init_animation`, and the fallback when `randr_monitor == -1` is the *root* centre `(root_width/2, root_height/2)` — not the primary monitor's centre.

### `44cfa0b` — "randr_mon position fix"

- Added the `else` fallback and the centre arithmetic (later corrected by `1c7466c`).
- **Commented out the Y half of `win_update_monitor`'s containment test** (`src/win.c:2591-2593`), leaving `e->x1 <= g.x && e->x2 >= g.x + widthb`.
- **Moved `mw->randr_monitor = -1`** from the top of `win_update_monitor` to *after* the loop (`src/win.c:2602`). Combined with `bb2b480`, this means a window that matches no monitor gets `-1`, but the field is no longer clobbered before the search.
- Fixed `x_update_randr_monitors`' guard from `(!crop_shadow_to_monitor || !animations)` to `!(crop_shadow_to_monitor || animations)` (`src/x.c:795`) — the first form disabled RandR whenever *either* option was off, so with `crop-shadow-to-monitor` unset (the default) monitors were never fetched at all and every animation fell back to the root centre. `debloat` later simplified this to `!ps->o.animations || !ps->randr_exists`.
- **Rewrite must preserve:** the X-axis-only monitor test (a window is "on" the first monitor whose horizontal span contains it, regardless of Y), and `-1` when nothing matches. If you implement the full 2-D test you will change which monitor centre zoom animations use on vertically-stacked setups.

### `bb2b480` — "randr anim fix"

- Made the `randr_monitor == -1` path in `init_animation` actually *use* the monitor it just found, instead of unconditionally falling back to the root centre (`src/win.c:480-487`).
- Removed the unconditional `mw->randr_monitor = -1` at the top of `win_update_monitor` (so a failed re-detection no longer wipes a previously valid value mid-call; `44cfa0b` restored the `-1` as the post-loop default).
- First narrowing of the `x_update_randr_monitors` guard to include `animations`.
- **Rewrite must preserve:** `init_animation` lazily resolves `randr_monitor` on first use and the resolution is *sticky* — once a window has a monitor index, `init_animation` reuses it without re-querying (`src/win.c:488-491`); only `configure_win` and `win_process_update_flags` refresh it.

### `36e6b73` — "randr extension"

- Replaced the custom `_NET_CURRENT_MON_CENTER` root-property protocol (a dwm patch) with RandR: dropped the atom from `ATOM_LIST1` (`src/atom.h`), deleted its `ev_property_notify` handler and its `session_init` bootstrap read, and dropped `ps->selmon_center_x/_y` from all animation code in favour of the locally computed `randr_mon_center_x/_y`.
- `ps->selmon_center_x/_y` still **exist** as dead fields in `session_t` (`src/common.h:198-199`); nothing reads or writes them. Do not port them.
- Introduced the `randr_mon_center_*` block at the top of `init_animation` (`src/win.c:479-491`).
- **Latent bug introduced here and never fixed: no `xcb_randr_select_input` was ever added**, so `ROOT_FLAGS_SCREEN_CHANGE` (`src/picom.h:29`, `src/event.c:744`) is dead code and monitor geometry is read exactly once, in `session_init` (`src/picom.c:1980`). See the callout in §4.17.
- **Rewrite must preserve (or consciously fix):** monitor geometry comes from `xcb_randr_get_monitors(root, active=true)` in monitor-list order, as `(x, y, width, height)` rects; the animation code only ever uses each monitor's **extents midpoint**; and — as shipped — it is a startup-only snapshot.

---

## 10. Quick reference: invariants a Rust port must hold

1. `state == MAPPED || state == UNMAPPED` ⟹ `opacity == opacity_target` (asserted in `run_fade`, `win_check_fade_finished`, `win_skip_fading`).
2. `state != UNMAPPED` ⟹ `win_image` may be bound; `state == UNMAPPED` ⟹ it is not (asserted in `destroy_backend`, `src/picom.c:390`).
3. Flag mutation on a `DESTROYING` window is a no-op; clear flags *before* entering that state.
4. All X queries happen inside the server grab, in the order of §5.2; rendering happens outside it.
5. `window_stack` is top-to-bottom; the paint list (`prev_trans` chain from the returned `bottom`) is bottom-to-top.
6. `pending_g` is X's truth; `g` is what we draw. Only `win_process_update_flags` and the animation stepper write `g`.
7. Every mutation of `g` must be bracketed by `add_damage_from_win` (old rect, then new rect).
8. `ever_damaged` gates painting; `handle_new_windows` must force it true for windows that were already viewable at startup.
