# jotacomp (picom fork, branch `rewrite`) — opacity & focus behavior, exact reference

Scope: everything needed to reimplement opacity/focus 1:1. All claims cite `file:line`
of the code in this repo as of branch `rewrite` (HEAD `8abeacf debloat`).

Config assumed in effect (repo root `picom.conf`):
`active-opacity=0.99`, `inactive-opacity=0.9`, `inactive-opacity-override=false`,
`detect-client-opacity=true`, `opacity-rule=["90:class_g='code' && focused", "80:class_g='code' && !focused"]`,
`focus-exclude=[class_g='Polybar', class_g='slop', name='slop']`,
`use-ewmh-active-win=true`, `mark-wmwin-focused=true`, `mark-ovredir-focused=true`,
`detect-transient=true`, `detect-client-leader=true`, `fading=true`,
`fade-in-step=0.04`, `fade-out-step=0.04`, `fade-delta=10`.

---

## 0. Option defaults (as quoted from the source)

All defaults are assigned in one designated initializer in `parse_config`
(`src/config.c:478`-`src/config.c:539`), before the libconfig file is read
(`src/config.c:545` calls `parse_config_libconfig`). Relevant entries, verbatim:

```c
	    .mark_wmwin_focused = false,          // src/config.c:485
	    .mark_ovredir_focused = false,         // src/config.c:486

	    .fade_in_step = 0.028,                 // src/config.c:502
	    .fade_out_step = 0.03,                 // src/config.c:503
	    .fade_delta = 10,                      // src/config.c:504
	    .fade_blacklist = NULL,                // src/config.c:505

	    .inactive_opacity = 1.0,               // src/config.c:519
	    .inactive_opacity_override = false,    // src/config.c:520
	    .active_opacity = 1.0,                 // src/config.c:521
	    .detect_client_opacity = false,        // src/config.c:522

	    .opacity_rules = NULL,                 // src/config.c:529

	    .use_ewmh_active_win = false,          // src/config.c:531
	    .focus_blacklist = NULL,               // src/config.c:532
	    .detect_transient = false,             // src/config.c:533
	    .detect_client_leader = false,         // src/config.c:534

	    .track_leader = false,                 // src/config.c:536
```

* **`frame-opacity` does not exist in this fork.** There is no `frame_opacity` field in
  `options_t` (`src/config.h:175`-`src/config.h:232` has no such member), no parsing in
  `src/options.c` or `src/config_libconfig.c`, and no `struct managed_win` member
  (`src/win.h:238`-`src/win.h:256` lists only `opacity`, `opacity_target`,
  `opacity_target_old`, `has_opacity_prop`, `opacity_prop`, `opacity_is_set`,
  `opacity_set`). The only remaining textual reference is
  `src/dbus.c:990 cdbus_m_win_get_do(frame_opacity, cdbus_reply_double);`, and
  **`dbus.c` is not compiled**: `src/meson.build:10-12` lists the sources and `dbus.c`
  is absent. So frame opacity is simply *not a feature* — the frame and the body of a
  window always get the same opacity. `WMODE_FRAME_TRANS` (`src/win_defs.h:25`) is
  therefore only reachable via ARGB-frame detection, not via a frame-opacity option.
* **`inactive-dim` / dim does not exist either** (no `inactive_dim` member in
  `src/config.h`), consistent with "no dim" in the brief.
* Per-wintype option defaults: `set_default_winopts` (`src/config.c:388`).
  * `opacity` per wintype defaults to **NaN**, explicitly meaning "unset":
    ```c
		if (!mask[i].opacity) {
			mask[i].opacity = true;
			// Opacity is not set to a concrete number here because the
			// opacity logic is complicated, and needs an "unset" state
			opt->wintype_option[i].opacity = NAN;
		}
    ```
    (`src/config.c:431`-`src/config.c:436`). `win_calc_opacity_target` tests it with
    `!safe_isnan(...)` (`src/win.c:1062`), so NaN = "skip this branch".
  * `focus` per wintype defaults to `true` for **all** wintypes
    (`src/config.c:415`-`src/config.c:418`) **except** `WINTYPE_UNKNOWN`,
    `WINTYPE_NORMAL`, `WINTYPE_UTILITY`, which are forced to `false`:
    ```c
	const wintype_t nofocus_type[] = {WINTYPE_UNKNOWN, WINTYPE_NORMAL, WINTYPE_UTILITY};
    ```
    (`src/config.c:399`-`src/config.c:405`). This is the single most consequential
    default for opacity: **only unknown/normal/utility windows can ever be "inactive"**.
    Every dialog, menu, dock, tooltip, notification, dropdown, popup, combo, dnd,
    toolbar, splash, desktop window is permanently `w->focused == true` and therefore
    never receives `inactive-opacity`.
  * `fade` per wintype defaults to the global `fading` flag (`src/config.c:411`-`:413`).
  * `animation` per wintype defaults to `OPEN_WINDOW_ANIMATION_INVALID`
    (`src/config.c:437`-`:440`).
* `track_leader` is a **derived** option, not user-settable:
  ```c
	// Determine whether we track window grouping
	if (opt->detect_transient || opt->detect_client_leader) {
		opt->track_leader = true;
	}
  ```
  (`src/options.c:622`-`src/options.c:625`). With the given config it is `true`.
* Value clamping: `inactive-opacity` and `active-opacity` go through `normalize_d`
  (`src/config_libconfig.c:249`, `src/config_libconfig.c:253`), i.e. clamped to
  `[0.0, 1.0]` (`src/utils.h:178`-`src/utils.h:180`, which calls
  `normalize_d_range(d, 0.0, 1.0)` at `src/utils.h:164`-`:170`). Same for
  `fade-in-step`/`fade-out-step` (`src/config_libconfig.c:233`, `:237`).
  `fade_delta` is floored to 1 (`src/options.c:612`).
* `opacity-rule` parsing: `parse_rule_opacity` (`src/config.c:280`) reads a `long` with
  `strtol`, rejects `val > 100 || val < 0` (`src/config.c:288`), requires a `:`
  separator (`src/config.c:296`), and stores the integer **as the `void *data` payload
  of the c2 condition** (`src/config.c:304`: `c2_parse(res, endptr, (void *)val)`).
  The array is walked backwards (`while (i--)` at `src/config_libconfig.c:148`-`:152`)
  while `c2_parse` **prepends** to the list (`src/c2.c:364`-`:365`), so the final
  linked-list order equals the config array order; `c2_match` returns the **first**
  match in that order (`src/c2.c:1670`-`:1683`).

---

## 1. Opacity computation

### 1.1 The function

`double win_calc_opacity_target(session_t *ps, const struct managed_win *w)` —
`src/win.c:1043` (declared `src/win.h:357`, marked `attr_pure`). Its own doc comment
(`src/win.c:1032`-`src/win.c:1036`) states the intended precedence:

```
 * inactive_opacity_override (if set, and unfocused) > _NET_WM_WINDOW_OPACITY (if
 * set) > opacity-rules (if matched) > window type default opacity >
 * active/inactive opacity
```

The body, exactly (`src/win.c:1043`-`src/win.c:1080`):

1. `double opacity = 1;` (`src/win.c:1044`) — the fallthrough default is **1.0**, not
   `active_opacity`.
2. `if (w->state == WSTATE_UNMAPPED) return 0;` (`src/win.c:1046`-`:1049`).
3. `if (w->state == WSTATE_UNMAPPING || w->state == WSTATE_DESTROYING) return 0;`
   (`src/win.c:1050`-`:1052`).
4. `if (w->state == WSTATE_FADING && (w->animation_is_tag & ANIM_FADE)) return 0;`
   (`src/win.c:1053`-`:1055`). **Dead code**: `ANIM_FADE` (`src/win.h:113`) is never
   set anywhere — the only reads are `src/win.c:1053`, `src/picom.c:634`,
   `src/picom.c:738`, and `animation_is_tag` is only ever assigned
   `CLEAR_MASK` (`src/win.c:478`), `|= ANIM_FAST|ANIM_SLOW` (`src/win.c:509`) or
   `= ANIM_IN_TAG` (`src/win.c:702`). A reimplementation can omit this branch.
5. The main chain (`src/win.c:1057`-`:1073`):
   ```c
	// Try obeying opacity property and window type opacity firstly
	if (w->has_opacity_prop) {
		opacity = ((double)w->opacity_prop) / OPAQUE;      // 1058-1059
	} else if (w->opacity_is_set) {
		opacity = w->opacity_set;                          // 1060-1061
	} else if (!safe_isnan(ps->o.wintype_option[w->window_type].opacity)) {
		opacity = ps->o.wintype_option[w->window_type].opacity;   // 1062-1063
	} else {
		// Respect active_opacity only when the window is physically focused
		if (win_is_focused_raw(ps, w))
			opacity = ps->o.active_opacity;            // 1067-1068
		else if (!w->focused)
			opacity = ps->o.inactive_opacity;          // 1069-1071
	}
   ```
   `OPAQUE` is `#define OPAQUE (0xffffffff)` (`src/win.c:48`), so the property is a
   32-bit cardinal scaled by `0xffffffff`.
6. The override (`src/win.c:1074`-`:1077`):
   ```c
	// respect inactive override
	if (ps->o.inactive_opacity_override && !w->focused) {
		opacity = ps->o.inactive_opacity;
	}
   ```
   With `inactive-opacity-override=false` this never fires.
7. `return opacity;` (`src/win.c:1079`).

### 1.2 Precedence, precisely

Highest to lowest, for a mapped window (`WSTATE_MAPPED`/`MAPPING`/`FADING`):

| # | Source | Field / option | Condition |
|---|---|---|---|
| 0 | window state | — | `UNMAPPED`/`UNMAPPING`/`DESTROYING` → **0.0**, short-circuits everything (`src/win.c:1046`-`:1052`) |
| 1 | `inactive-opacity-override` | `ps->o.inactive_opacity` | applied *last*, overwrites everything below, only when `!w->focused` (`src/win.c:1075`). **Disabled in this config.** |
| 2 | `_NET_WM_WINDOW_OPACITY` | `w->has_opacity_prop` → `w->opacity_prop / 0xffffffff` | `src/win.c:1058` |
| 3 | `opacity-rule` match | `w->opacity_is_set` → `w->opacity_set` | `src/win.c:1060` |
| 4 | per-wintype `opacity` | `ps->o.wintype_option[type].opacity` | only if not NaN; **all NaN in this config** (`src/win.c:1062`, `src/config.c:435`) |
| 5a | `active-opacity` | `ps->o.active_opacity` | only if `win_is_focused_raw(ps, w)` (`src/win.c:1067`) |
| 5b | `inactive-opacity` | `ps->o.inactive_opacity` | only if `!win_is_focused_raw(...)` **and** `!w->focused` (`src/win.c:1069`) |
| 6 | implicit | `1.0` | everything else (`src/win.c:1044`) |

Two distinct notions of focus are used in the same function and must not be conflated:

* `win_is_focused_raw(ps, w)` — `src/win.c:2969`-`src/win.c:2971`:
  ```c
	return w->a.map_state == XCB_MAP_STATE_VIEWABLE && ps->active_win == w;
  ```
  "physically focused": the one window that is `ps->active_win`. Gates
  **active-opacity** (5a).
* `w->focused` (`src/win.h:225`) — the *computed*, rule-augmented flag from
  `win_update_focused` (§3). Gates **inactive-opacity** (5b) and the override (1).

Consequence: a window can be neither active nor inactive. If `w->focused == true` but
it is not `ps->active_win` (focus-exclude match, wmwin, ovredir, active leader group,
or a wintype whose `focus` default is `true`), *neither* branch 5a nor 5b runs and the
opacity stays at the initialized **1.0** — it does **not** get `active-opacity`.

### 1.3 Where `opacity_is_set` / `opacity_set` come from

`win_update_opacity_rule` — `src/win.c:1334`-`src/win.c:1349`:

```c
void win_update_opacity_rule(session_t *ps, struct managed_win *w) {
	if (w->a.map_state != XCB_MAP_STATE_VIEWABLE) {
		return;                                  // 1335-1337: no-op when not viewable
	}
	double opacity = 1.0;
	bool is_set = false;
	void *val = NULL;
	if (c2_match(ps, w, ps->o.opacity_rules, &val)) {
		opacity = ((double)(long)val) / 100.0;   // 1342-1343
		is_set = true;
	}
	w->opacity_set = opacity;                        // 1347
	w->opacity_is_set = is_set;                      // 1348
}
```

* The rule payload is a percentage 0..100 divided by 100 → `90` becomes `0.9`.
* Early return when the window is not viewable means the *stale* `opacity_is_set` /
  `opacity_set` survive across unmap; harmless because `win_calc_opacity_target`
  returns 0 for non-mapped states first.
* Initial values: `.opacity_is_set = false`, `.opacity_set = 1` (`src/win.c:1711`-`:1712`).

### 1.4 Where `has_opacity_prop` / `opacity_prop` come from, and the `detect-client-opacity` no-op

`win_update_opacity_prop` — `src/win.c:2123`-`src/win.c:2140`:

```c
void win_update_opacity_prop(session_t *ps, struct managed_win *w) {
	// get frame opacity first
	w->has_opacity_prop = wid_get_opacity_prop(ps, w->base.id, OPAQUE, &w->opacity_prop);
	if (w->has_opacity_prop) {
		// opacity found
		return;
	}
	if (ps->o.detect_client_opacity && w->client_win && w->base.id == w->client_win) {
		// checking client opacity not allowed
		return;
	}
	// get client opacity
	w->has_opacity_prop =
	    wid_get_opacity_prop(ps, w->client_win, OPAQUE, &w->opacity_prop);
}
```

`wid_get_opacity_prop` (`src/win.c:970`-`src/win.c:986`) does a single
`x_get_prop(c, wid, _NET_WM_WINDOW_OPACITY, 1, XCB_ATOM_CARDINAL, 32)` and returns
true iff `prop.nitems != 0`, writing `*prop.c32` into `*out`.

**`detect-client-opacity` is behaviorally a no-op in this code path** (and it is
referenced nowhere else: the only occurrences in the whole tree are
`src/config.c:522` default, `src/config_libconfig.c:273` parse, `src/options.c:379`
CLI, and `src/win.c:2132`):

* The frame window (`w->base.id`) is always probed first, unconditionally.
* The guard only fires when `w->base.id == w->client_win`, i.e. the frame *is* the
  client — in which case the second probe would read the exact same window and return
  the exact same `false`. Skipping it changes nothing but one round trip.
* When `w->base.id != w->client_win` (the reparented case, i.e. every i3 client), the
  client's `_NET_WM_WINDOW_OPACITY` is read **regardless of `detect-client-opacity`**.

So: reimplement as "read `_NET_WM_WINDOW_OPACITY` on the frame; if absent, read it on
the client window" and the `detect-client-opacity` flag can be dropped without any
observable difference.

Initial values: `.has_opacity_prop = false`, `.opacity_prop = OPAQUE`
(`src/win.c:1709`-`:1710`).

### 1.5 `c2_match` semantics that matter for the rules

* `c2_match` walks the condition list and returns on the first match, writing that
  condition's payload into `*pdata` (`src/c2.c:1670`-`:1683`). It asserts
  `ps->server_grabbed`, so all rule evaluation happens inside the grabbed critical
  section.
* Predefined integer target `focused` → `C2_L_PFOCUSED` (`src/c2.c:198`) evaluates to
  **`win_is_focused_raw(ps, w)`** (`src/c2.c:1360`-`:1362`), *not* `w->focused`.
  This is the crux for the `code` rules: they follow the *physical* active window and
  are unaffected by focus-exclude, mark-wmwin/ovredir-focused, or leader grouping.
* `wmwin` → `C2_L_PWMWIN` (`src/c2.c:199`) evaluates to `w->wmwin` (`src/c2.c:1363`).
* String targets are cached struct fields: `window_type` → `WINTYPES[w->window_type]`,
  `name` → `w->name`, `class_g` → `w->class_general`, `class_i` → `w->class_instance`,
  `role` → `w->role` (`src/c2.c:1438`-`:1449`). All of those are read from the
  **client** window (§4).
* For raw-property conditions (e.g. `_GTK_FRAME_EXTENTS@:c` in `picom.conf`), the
  queried window is
  `const xcb_window_t wid = (pleaf->tgt_onframe ? w->client_win : w->base.id);`
  (`src/c2.c:1323`), and `tgt_onframe` is set by the `@` suffix (`src/c2.c:603`-`:605`).
  Note the naming is inverted relative to intuition: **`@` means "read from the client
  window"**, no `@` means "read from the frame/toplevel".

### 1.6 Truth table — normal window (`WINTYPE_NORMAL`), mapped, this config

Assumptions: `w->state == WSTATE_MAPPED`, `window_type == WINTYPE_NORMAL`
(so `wintype_option[NORMAL].focus == false`, `src/config.c:399`-`:405`, and
`wintype_option[NORMAL].opacity == NaN`, `src/config.c:435`), not matched by
`focus-exclude`, `wmwin == false`, `base.id != client_win` (reparented by i3, so
`mark-ovredir-focused` cannot apply), and **not** in the active leader group.
`R` = an `opacity-rule` matched (value `r`, already divided by 100);
`P` = `_NET_WM_WINDOW_OPACITY` present on frame or client (value `v = prop/0xffffffff`);
`F` = `win_is_focused_raw` (i.e. `ps->active_win == w`).

| R (rule match) | P (client/frame `_NET_WM_WINDOW_OPACITY`) | F (raw focused) | `w->focused` | resulting `opacity_target` | why |
|---|---|---|---|---|---|
| no | no | **yes** | true | **0.99** (`active-opacity`) | `src/win.c:1067`-`:1068` |
| no | no | no | false | **0.90** (`inactive-opacity`) | `src/win.c:1069`-`:1071` |
| no | **yes** (`v`) | yes | true | **`v`** | `src/win.c:1058`-`:1059` wins over 5a |
| no | **yes** (`v`) | no | false | **`v`** | property beats `inactive-opacity` (override is off) |
| **yes** (`r`) | no | yes | true | **`r`** | `src/win.c:1060`-`:1061` wins over 5a |
| **yes** (`r`) | no | no | false | **`r`** | rule beats `inactive-opacity` |
| **yes** (`r`) | **yes** (`v`) | yes | true | **`v`** | property beats rule (`src/win.c:1058` before `:1060`) |
| **yes** (`r`) | **yes** (`v`) | no | false | **`v`** | property beats rule |

Additional rows worth spelling out (same window type, but `w->focused` forced true by
one of the §3 rules while not being `ps->active_win`):

| R | P | F | `w->focused` | result | why |
|---|---|---|---|---|---|
| no | no | no | **true** (focus-exclude / wmwin / ovredir / active leader group / wintype focus=true) | **1.00** | neither 5a (`F` false) nor 5b (`!focused` false) runs; falls through to the `opacity = 1` initializer (`src/win.c:1044`) |

If `inactive-opacity-override` were `true`, every row with `w->focused == false` would
collapse to `0.90` regardless of R and P (`src/win.c:1075`-`:1077`).

### 1.7 Concrete cases from this config

**`class_g = 'code'` (VS Code, `WINTYPE_NORMAL`, no `_NET_WM_WINDOW_OPACITY`)**

* Focused (it is `ps->active_win`): rule `"90:class_g = 'code' && focused"` matches
  (`focused` = `win_is_focused_raw`, `src/c2.c:1361`) → `opacity_set = 0.9`,
  `opacity_is_set = true` → `win_calc_opacity_target` takes the `opacity_is_set` branch
  (`src/win.c:1060`) → **0.90**. `active-opacity (0.99)` is *not* applied.
* Unfocused: rule `"80:class_g = 'code' && !focused"` matches → **0.80**.
  `inactive-opacity (0.9)` is *not* applied.
* If several `code` windows exist and they share a `WM_CLIENT_LEADER` (so the leader
  group makes the unfocused ones `w->focused == true`), the *rules* still win, because
  they precede the active/inactive branch — the unfocused ones stay at 0.80. The leader
  group only matters for windows with no rule and no opacity property.
* If VS Code ever set `_NET_WM_WINDOW_OPACITY` itself, that value would win over both
  rules (`src/win.c:1058`).

**`class_g = 'Polybar'` (focus-excluded, typically `WINTYPE_DOCK`)**

* `win_update_focused` sets `w->focused = true` via the focus-exclude clause
  (`src/win.c:143`-`:145`) — and additionally, being a `dock`, its wintype `focus`
  default is already `true` (`src/config.c:415`-`:418`), so the same result would hold
  with an empty `focus-exclude`.
* No opacity rule matches it, no `_NET_WM_WINDOW_OPACITY`, wintype opacity is NaN,
  `win_is_focused_raw` is false (it is not `ps->active_win`), `!w->focused` is false
  → **opacity 1.00** (fully opaque), from the `opacity = 1` initializer
  (`src/win.c:1044`).
* i.e. focus-exclude does **not** make a window "active" (0.99); it makes it
  "never inactive" (1.0). Same for `slop`.

**A dialog / menu / tooltip / notification with no rule and no property**

* `wintype_option[type].focus == true` → `w->focused = true` unconditionally
  (`src/win.c:141`-`:145`) → **1.00** when not `ps->active_win`, **0.99** when it is
  (`win_is_focused_raw` true → 5a).

---

## 2. Target opacity → actual opacity (fading)

### 2.1 State and fields

* `w->opacity` (`src/win.h:241`) — current, rendered opacity.
* `w->opacity_target` (`src/win.h:243`) — where it is heading.
* `w->opacity_target_old` (`src/win.h:245`) — the value it is coming *from*; used by
  the render/animation code, maintained by the transitions below.
* `w->state` — the `WSTATE_*` machine documented as a table in
  `src/win_defs.h:30`-`src/win_defs.h:60`.
* Initial values for a newly managed window: `.opacity = 0`, `.opacity_target = 0`
  (`src/win.c:1707`-`:1708`).

There is **no `win_set_opacity` function** in this fork. The entry points are
`win_update_opacity_target` and the two map/unmap start routines.

### 2.2 `win_update_opacity_target`

`src/win.c:2683`-`src/win.c:2734` (forward-declared `src/win.c:65`; `static` — internal
to `win.c`):

```c
void win_update_opacity_target(session_t *ps, struct managed_win *w) {
	auto opacity_target_old = w->opacity_target;
	w->opacity_target = win_calc_opacity_target(ps, w);   // 2685
	if (opacity_target_old == w->opacity_target) {
		return;                                            // 2687-2689: nothing to do
	}
	if (w->state == WSTATE_MAPPED) {
		// Opacity target changed while MAPPED. Transition to FADING.
		assert(w->opacity == opacity_target_old);
		w->opacity_target_old = opacity_target_old;
		w->state = WSTATE_FADING;                          // 2691-2700
	} else if (w->state == WSTATE_MAPPING) {
		if (w->opacity >= w->opacity_target) {             // 2702
			map_win_finish(w);                         // -> WSTATE_MAPPED
			w->opacity_target_old = fmax(opacity_target_old, w->opacity);
			w->state = WSTATE_FADING;                  // 2703-2713
		}
	} else if (w->state == WSTATE_FADING) {
		if ((w->opacity < opacity_target_old && w->opacity > w->opacity_target) ||
		    (w->opacity > opacity_target_old && w->opacity < w->opacity_target)) {
			w->opacity_target_old = opacity_target_old;  // 2716-2726
		}
	}
	if (!ps->redirected) {
		CHECK(!win_skip_fading(ps, w));                    // 2729-2731
	}
}
```

Note the last clause: when the compositor is not redirected there is no fading at all —
`win_skip_fading` snaps `opacity` to `opacity_target` immediately
(`src/win.c:2576`-`:2584`).

### 2.3 Map / unmap transitions

* `map_win_start` (`src/win.c:2608`): sets `w->a.map_state = XCB_MAP_STATE_VIEWABLE`
  (`src/win.c:2648`), `w->state = WSTATE_MAPPING` (`src/win.c:2658`),
  `w->opacity_target_old = 0` (`src/win.c:2659`),
  `w->opacity_target = win_calc_opacity_target(ps, w)` (`src/win.c:2660`).
  `w->opacity` is left as-is (0 for a brand new window) → fade-in from 0.
  If `!ps->redirected`, `win_skip_fading` snaps (`src/win.c:2675`-`:2677`).
  `map_win_finish` is just `w->in_openclose = false; w->state = WSTATE_MAPPED;`
  (`src/win.c:2321`-`:2324`).
* `unmap_win_start` (`src/win.c:2477`-onwards): `w->a.map_state = XCB_MAP_STATE_UNMAPPED`
  (`src/win.c:2510`), `w->state = WSTATE_UNMAPPING` (`src/win.c:2511`),
  `w->opacity_target_old = fmax(w->opacity_target, w->opacity_target_old)`
  (`src/win.c:2512`), `w->opacity_target = win_calc_opacity_target(ps, w)`
  (`src/win.c:2513`) — which now returns **0** because the state is `UNMAPPING`
  (`src/win.c:1050`) → fade-out to 0. Explicit comment at `src/win.c:2507`-`:2508`:
  "Note we don't update focused window here. This will either be triggered by
  subsequence Focus{In, Out} event, or by recheck_focus".
* `destroy_win_start` (`src/win.c:2415`-onwards): `mw->state = WSTATE_DESTROYING`,
  `mw->a.map_state = XCB_MAP_STATE_UNMAPPED` (`src/win.c:2463`-`:2464`), so the target
  becomes 0 as well.

### 2.4 The fade step itself

`run_fade` — `src/picom.c:210`-`src/picom.c:246`:

```c
	if (w->state == WSTATE_MAPPED || w->state == WSTATE_UNMAPPED) {
		assert(w->opacity_target == w->opacity);
		return false;                      // 212-216: not fading
	}
	if (!win_should_fade(ps, w)) {
		w->opacity = w->opacity_target;    // 218-221: fade-excluded -> snap
	}
	if (w->opacity == w->opacity_target) {
		return false;                      // 222-229: reached
	}
	if (steps) {
		if (w->opacity < w->opacity_target) {
			w->opacity = clamp(w->opacity + ps->o.fade_in_step * (double)steps,
			                   0.0, w->opacity_target);          // 233-236
		} else {
			w->opacity = clamp(w->opacity - ps->o.fade_out_step * (double)steps,
			                   w->opacity_target, 1);            // 237-239
		}
	}
	return true;
```

* `steps` is computed once per frame in `paint_preprocess`:
  `steps = (now - ps->fade_time) / ps->o.fade_delta;` then
  `ps->fade_time += steps * ps->o.fade_delta;` (`src/picom.c:591`-`:601`). With
  `fade-delta=10` that is one step per 10 ms of wall clock, and each step moves opacity
  by `fade-in-step`/`fade-out-step` = 0.04 in this config. Fade-in clamps to
  `[0, opacity_target]`, fade-out clamps to `[opacity_target, 1]`.
* `win_should_fade` — `src/win.c:1085`-`:1096`: `fade_force` (D-Bus, always `UNSET`
  here since `dbus.c` is not built, init `src/win.c:1673`) → `w->fade_excluded`
  (computed from `fade-exclude` in `win_on_factor_change`, `src/win.c:1375`) →
  `ps->o.wintype_option[w->window_type].fade`.
* `run_fade` is called per window from `paint_preprocess` (`src/picom.c:782`), then
  `win_check_fade_finished` (`src/picom.c:795`) performs the terminal state transition:
  `UNMAPPING → unmap_win_finish`, `DESTROYING → destroy_win_finish` (frees the window),
  `MAPPING → map_win_finish`, `FADING → WSTATE_MAPPED` (`src/win.c:2553`-`:2573`).
* Damage is added when `w->opacity != opacity_old` (`src/picom.c:790`-`:793`).
* Animation interaction (fork-specific): while a geometry animation is in progress and
  the window is `WSTATE_FADING` without `ANIM_FADE`, `opacity_target` is *recomputed
  inline every frame*: `src/picom.c:634`
  `if (w->state == WSTATE_FADING && !(w->animation_is_tag & ANIM_FADE)) w->opacity_target = win_calc_opacity_target(ps, w);`
  and when the animation completes, `w->opacity` is **snapped** to the target:
  `src/picom.c:776` `w->opacity = win_calc_opacity_target(ps, w);` (inside the
  `animation_progress >= 0.999999999` block, `src/picom.c:770`-`:777`). So a window that
  is animating position/size does not fade smoothly at the end — it jumps.
* `win_calc_mode` (`src/win.c:999`) reads `w->opacity < 1.0` to decide
  `WMODE_TRANS`, so opacity feeds back into blur/shadow/paint decisions;
  `w->mode = win_calc_mode(w)` is refreshed in `win_on_factor_change`
  (`src/win.c:1366`).

### 2.5 Where the opacity target is recalculated

| Trigger | Path | Citation |
|---|---|---|
| `_NET_WM_WINDOW_OPACITY` PropertyNotify (frame or client) | `ev_property_notify` → `win_set_property_stale` → `win_update_properties` → `win_update_opacity_prop` **+ explicit** `win_update_opacity_target` | `src/event.c:505`-`:510`, `src/win.c:434`-`:439` |
| Any "factor change" (focus change, class/name/role change, `_NET_WM_WINDOW_TYPE` change, geometry change, leader change, WM_STATE/client change) | `win_on_factor_change` → `win_update_opacity_rule` → `win_update_opacity_target` | `src/win.c:1356`-`:1380` (`win_update_focused` at `:1360`, `win_update_opacity_rule` at `:1369`, `win_update_opacity_target` at `:1377`) |
| Window mapped | `map_win_start` | `src/win.c:2660` |
| Window unmapped | `unmap_win_start` | `src/win.c:2513` |
| Every frame while animating | `paint_preprocess` | `src/picom.c:634`, `src/picom.c:776` |
| `WIN_FLAGS_FACTOR_CHANGED` set by ConfigureNotify (position/size change) | `configure_win` → flag → `win_process_update_flags` → `win_on_factor_change` | `src/event.c:217`, `src/win.c:771`-`:773` |
| A tracked c2 atom (any atom used in a condition, e.g. `_GTK_FRAME_EXTENTS`, `_NET_WM_STATE`) changes | `ev_property_notify` tail loop → `WIN_FLAGS_FACTOR_CHANGED` | `src/event.c:562`-`:576` |

`win_on_factor_change` — `src/win.c:1356`-`:1380` — is the single funnel, and its order
is load-bearing:

```c
void win_on_factor_change(session_t *ps, struct managed_win *w) {
	// Focus needs to be updated first, as other rules might depend on the
	// focused state of the window
	win_update_focused(ps, w);                  // 1360
	... win_determine_shadow / blur / rounded corners ...
	w->mode = win_calc_mode(w);                 // 1366
	win_update_opacity_rule(ps, w);             // 1369
	if (w->a.map_state == XCB_MAP_STATE_VIEWABLE) {
		w->unredir_if_possible_excluded = c2_match(..., unredir_if_possible_blacklist, ...);
	}
	w->fade_excluded = c2_match(ps, w, ps->o.fade_blacklist, NULL);   // 1375
	win_update_opacity_target(ps, w);           // 1377
	w->reg_ignore_valid = false;
}
```

All property updates are batched: `ev_property_notify` only sets
`ps->pending_updates = true` plus a per-window stale bit (`src/event.c:470`,
`win_set_property_stale`), and the actual X queries happen later, inside the grabbed
critical section, from `win_process_update_flags` → `win_update_properties`
(`src/win.c:429`-`:474`) and then `win_on_factor_change` last
(`src/win.c:769`-`:773`: "Factor change flags could be set by previous stages, so must
be handled last").

---

## 3. Focus

### 3.1 `win_update_focused`

`static void win_update_focused(session_t *ps, struct managed_win *w)` —
`src/win.c:133`-`src/win.c:156`, verbatim:

```c
static void win_update_focused(session_t *ps, struct managed_win *w) {
	if (UNSET != w->focused_force) {
		w->focused = w->focused_force;                       // 134-135
	} else {
		w->focused = win_is_focused_raw(ps, w);              // 137

		// Use wintype_focus, and treat WM windows and override-redirected
		// windows specially
		if (ps->o.wintype_option[w->window_type].focus ||
		    (ps->o.mark_wmwin_focused && w->wmwin) ||
		    (ps->o.mark_ovredir_focused && w->base.id == w->client_win && !w->wmwin) ||
		    (w->a.map_state == XCB_MAP_STATE_VIEWABLE &&
		     c2_match(ps, w, ps->o.focus_blacklist, NULL))) {
			w->focused = true;                           // 141-147
		}

		// If window grouping detection is enabled, mark the window active if
		// its group is
		if (ps->o.track_leader && ps->active_leader &&
		    win_get_leader(ps, w) == ps->active_leader) {
			w->focused = true;                           // 150-154
		}
	}
}
```

So `w->focused` is a pure OR of five conditions:

1. `win_is_focused_raw(ps, w)` — mapped **and** `ps->active_win == w`
   (`src/win.c:2969`).
2. `wintype_option[w->window_type].focus` — true for every wintype except
   `UNKNOWN`/`NORMAL`/`UTILITY` (§0).
3. `mark_wmwin_focused && w->wmwin`.
4. `mark_ovredir_focused && w->base.id == w->client_win && !w->wmwin`.
5. `map_state == VIEWABLE && c2_match(focus_blacklist)` — the `focus-exclude` list.
6. `track_leader && ps->active_leader && win_get_leader(ps, w) == ps->active_leader`.

`w->focused_force` (`src/win.h:227`) is only settable over D-Bus
(`win_set_focused_force`, `src/win.c:1252`) and `dbus.c` is not compiled, so it is
permanently `UNSET` (initialized `src/win.c:1675`).

`win_update_focused` has exactly **one** caller: `win_on_factor_change`
(`src/win.c:1360`). There is no other path that writes `w->focused`.

### 3.2 What a "WM window" is (`wmwin`)

Field doc, `src/win.h:214`-`:217`:

```c
	/// Whether it looks like a WM window. We consider a window WM window if
	/// it does not have a decedent with WM_STATE and it is not override-
	/// redirected itself.
	bool wmwin;
```

It is computed in exactly one place, `win_recheck_client`
(`src/win.c:1539`-`:1566`):

```c
void win_recheck_client(session_t *ps, struct managed_win *w) {
	assert(ps->server_grabbed);
	w->wmwin = false;                                    // 1542
	xcb_window_t cw = find_client_win(ps, w->base.id);   // 1548
	...
	if (!cw) {
		cw = w->base.id;
		w->wmwin = !w->a.override_redirect;           // 1554-1556
	}
	if (w->client_win && w->client_win != cw) {
		win_unmark_client(ps, w);                     // 1561-1563
	}
	win_mark_client(ps, w, cw);                          // 1565
}
```

Therefore:

* `wmwin == true` ⟺ no window in the subtree rooted at the toplevel has `WM_STATE`
  **and** the toplevel is not override-redirect. Under a reparenting WM this is the
  WM's own decoration/utility windows, and transiently a frame whose client has not yet
  gained `WM_STATE`.
* `wmwin == false` for every ordinary i3 client (the frame's child has `WM_STATE`) and
  for every override-redirect popup (no `WM_STATE` anywhere, but override-redirect).
* `w->base.id == w->client_win` happens in two distinct situations, and clause 4
  (`mark-ovredir-focused`) covers **both**:
  * No `WM_STATE` found anywhere and the window *is* override-redirect
    (`cw = base.id`, `wmwin = false`) — the intended "override-redirected" case.
  * The toplevel itself carries `WM_STATE` (`find_client_win` returns `w` at
    `src/win.c:1507`-`:1509`), so `cw == base.id` and `wmwin` stays `false`. This is a
    non-reparented client. With `mark-ovredir-focused=true`, such a window is treated
    as focused (opacity 1.0) even though it is not override-redirect. Under i3 (which
    reparents) this does not normally arise for clients, but it does for anything the
    WM leaves unreparented.
* With `mark-wmwin-focused=true` **and** `mark-ovredir-focused=true` together, every
  toplevel that has no separate client window is `w->focused = true` regardless of
  which branch applies (`wmwin` → clause 3; `!wmwin` → clause 4, since
  `base.id == client_win` in that case). The two flags are jointly exhaustive over the
  "no distinct client" case.

### 3.3 `ps->active_win`: who sets it and from what

* `ps->active_win` is `struct managed_win *` (`src/common.h:290`), initialized `NULL`
  (`src/picom.c:1605`).
* Sole writer of the "set" direction: `win_set_focused`
  (`src/win.c:2004`-`src/win.c:2022`):
  ```c
  void win_set_focused(session_t *ps, struct managed_win *w) {
	// Unmapped windows will have their focused state reset on map
	if (w->a.map_state != XCB_MAP_STATE_VIEWABLE) {
		return;                                 // 2006-2008
	}
	if (win_is_focused_raw(ps, w)) {
		return;                                 // 2010-2012: already focused, no-op
	}
	auto old_active_win = ps->active_win;
	ps->active_win = w;                             // 2014-2015
	assert(win_is_focused_raw(ps, w));
	if (old_active_win) {
		win_on_focus_change(ps, old_active_win); // 2018-2020
	}
	win_on_focus_change(ps, w);                     // 2021
  }
  ```
  Note it **never unfocuses**: the only way `active_win` becomes `NULL` is destruction
  (see below). If the EWMH active window becomes a window picom doesn't know, the
  previous `active_win` keeps its focus.
* Cleared to `NULL` only in `destroy_win_finish` when the destroyed window was the
  active one (`src/win.c:2295`-`:2304`), with the comment "Usually, the window cannot
  be the focused at destruction… We do this check just to be completely sure we don't
  have dangling references."
* Callers of `win_set_focused`: `update_ewmh_active_win` (`src/picom.c:330`) and
  `recheck_focus` (`src/picom.c:366`). Nothing else.

`update_ewmh_active_win` — `src/picom.c:322`-`:331`:

```c
void update_ewmh_active_win(session_t *ps) {
	xcb_window_t wid = wid_get_prop_window(ps->c, ps->root, ps->atoms->a_NET_ACTIVE_WINDOW);
	auto w = find_win_all(ps, wid);
	// Mark the window focused. No need to unfocus the previous one.
	if (w) {
		win_set_focused(ps, w);
	}
}
```

Its doc comment (`src/picom.c:316`-`:318`): "Does not change anything if we fail to get
the attribute or the window returned could not be found."

`recheck_focus` — `src/picom.c:341`-`:369`:

```c
static void recheck_focus(session_t *ps) {
	// Use EWMH _NET_ACTIVE_WINDOW if enabled
	if (ps->o.use_ewmh_active_win) {
		update_ewmh_active_win(ps);
		return;                                    // 343-346
	}
	// ... otherwise XGetInputFocus:
	xcb_get_input_focus_reply_t *reply = xcb_get_input_focus_reply(ps->c, xcb_get_input_focus(ps->c), NULL);
	if (reply) { wid = reply->focus; free(reply); }   // 350-357
	auto w = find_win_all(ps, wid);
	if (w) { win_set_focused(ps, w); return; }        // 365-368
}
```

With `use-ewmh-active-win=true`, `XGetInputFocus` is never consulted for the focus
decision (but see §3.5 — it *is* consulted as a cheap "did anything change" probe).

`wid_get_prop_window` (`src/x.c:97`-`:110`) reads one 32-bit `XCB_ATOM_WINDOW` item and
returns `XCB_NONE` when absent.

### 3.4 Resolving `_NET_ACTIVE_WINDOW` to a managed window (client id vs frame id)

`find_win_all` — `src/picom.c:143`-`:153`:

```c
static inline struct managed_win *find_win_all(session_t *ps, const xcb_window_t wid) {
	if (!wid || PointerRoot == wid || wid == ps->root || wid == ps->overlay)
		return NULL;
	auto w = find_managed_win(ps, wid);                   // 1. exact toplevel match
	if (!w)
		w = find_toplevel(ps, wid);                   // 2. wid is a client window
	if (!w)
		w = find_managed_window_or_parent(ps, wid);    // 3. walk up the X tree
	return w;
}
```

This is exactly the i3 case: i3 sets `_NET_ACTIVE_WINDOW` to the **client** window, not
to its frame. Step 1 fails (picom manages the frame, which is the child of root), step 2
succeeds:

* `find_managed_win` (`src/win.c:2751`-`:2760`): hash lookup on `ps->windows` by
  toplevel id, requires `w->managed`.
* `find_toplevel` (`src/win.c:2768`-`:2786`): **linear scan** over all managed windows
  comparing `mw->client_win == id`. Doc: "Find out the WM frame of a client window using
  existing data." Returns the frame whose recorded client is `id`. This depends entirely
  on `win_recheck_client` having already run for that frame.
* `find_managed_window_or_parent` (`src/win.c:2794`-`:2820`): repeated
  `xcb_query_tree` walking `wid` up toward the root until a known `struct win` is found;
  returns it only if `managed`. This is the fallback for nested windows (e.g.
  `_NET_ACTIVE_WINDOW` pointing at a sub-window of a client).

So `ps->active_win` is always the **frame / toplevel** `managed_win`, never the client
window object — there is no separate object for the client. All "is this window
focused" checks (`win_is_focused_raw`, `c2`'s `focused`) compare against that toplevel.

### 3.5 Which events trigger focus recomputation

* **FocusIn / FocusOut** (`src/event.c:713`-`:714` dispatch): the handlers
  `ev_focus_in` (`src/event.c:173`-`:177`) and `ev_focus_out`
  (`src/event.c:179`-`:183`) do nothing but log and set
  `ps->pending_updates = true;`. They never inspect `ev->window`.
  Moreover, with `use-ewmh-active-win=true` picom **does not even select for**
  `FocusChange`: `determine_evmask` (`src/picom.c:294`-`:312`):
  ```c
	if (mode == WIN_EVMODE_FRAME || ((w = find_managed_win(ps, wid)) && w->a.map_state == XCB_MAP_STATE_VIEWABLE)) {
		evmask |= XCB_EVENT_MASK_PROPERTY_CHANGE | XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY;
		if (!ps->o.use_ewmh_active_win) {
			evmask |= XCB_EVENT_MASK_FOCUS_CHANGE;      // 300-302
		}
	}
	if (mode == WIN_EVMODE_CLIENT || ((w = find_toplevel(ps, wid)) && w->a.map_state == XCB_MAP_STATE_VIEWABLE)) {
		evmask |= XCB_EVENT_MASK_PROPERTY_CHANGE;           // 307-310
	}
  ```
  → in this configuration FocusIn/FocusOut are effectively never delivered for windows.
* **PropertyNotify on the root for `_NET_ACTIVE_WINDOW`** — `src/event.c:454`-`:460`:
  ```c
	if (ps->root == ev->window) {
		if (ps->o.use_ewmh_active_win && ps->atoms->a_NET_ACTIVE_WINDOW == ev->atom) {
			// to update focus
			ps->pending_updates = true;
		} else { ... root background ... }
		// Unconcerned about any other proprties on root window
		return;
	}
  ```
  This is the **only** focus signal in this configuration. It just raises
  `pending_updates`; no window is touched here.
* **MapNotify** — `src/event.c:303`-`:305`: `ps->pending_updates = true;` with the
  comment "FocusIn/Out may be ignored when the window is unmapped, so we must recheck
  focus here".
* The actual recomputation happens once per main-loop iteration, inside the server
  grab, in `draw_callback_impl` (`src/picom.c:1420`-`:1427`):
  ```c
	{
		auto r = xcb_get_input_focus_reply(ps->c, xcb_get_input_focus(ps->c), NULL);
		if (!ps->active_win || (r && r->focus != ps->active_win->base.id)) {
			recheck_focus(ps);
		}
		free(r);
	}
  ```
  Note the subtlety: the *guard* uses `XGetInputFocus` even when
  `use-ewmh-active-win=true`, and compares the X input focus against
  `ps->active_win->base.id` — the **frame** id. Under i3 the X input focus is the
  **client** window, so `r->focus != ps->active_win->base.id` is essentially always
  true and `recheck_focus` (hence a full `_NET_ACTIVE_WINDOW` read) runs on **every
  frame of the main loop**, not only when the property changes. Whether that read
  changes anything is then decided by the `win_is_focused_raw` early-out in
  `win_set_focused` (`src/win.c:2010`). This block runs after
  `handle_new_windows`/`handle_root_flags`/`refresh_windows` and before
  `refresh_images` (`src/picom.c:1408`-`:1430`).
* Because `win_set_focused` calls `win_on_focus_change` → `win_on_factor_change` →
  `win_update_focused` for **both** the old and the new active window
  (`src/win.c:2018`-`:2021`), only those two windows (plus the two leader groups) are
  recomputed on a focus switch — not the whole stack.

### 3.6 `win_on_focus_change` and leader-group propagation

`src/win.c:1975`-`src/win.c:2001`:

```c
static void win_on_focus_change(session_t *ps, struct managed_win *w) {
	if (ps->o.track_leader) {
		xcb_window_t leader = win_get_leader(ps, w);
		// If the window gets focused, replace the old active_leader
		if (win_is_focused_raw(ps, w) && leader != ps->active_leader) {
			xcb_window_t active_leader_old = ps->active_leader;
			ps->active_leader = leader;
			group_on_factor_change(ps, active_leader_old);
			group_on_factor_change(ps, leader);              // 1981-1988
		}
		// If the group get unfocused, remove it from active_leader
		else if (!win_is_focused_raw(ps, w) && leader &&
		         leader == ps->active_leader && !group_is_focused(ps, leader)) {
			ps->active_leader = XCB_NONE;
			group_on_factor_change(ps, leader);              // 1990-1994
		}
	}
	// Update everything related to conditions
	win_on_factor_change(ps, w);                                     // 1999
}
```

* `group_on_factor_change` (`src/win.c:163`-`:180`) iterates **all** windows
  (`HASH_ITER2(ps->windows, w)`), skips unmanaged, and calls `win_on_factor_change` for
  every one whose `win_get_leader` equals the given leader. `leader == 0` returns
  immediately (`src/win.c:164`-`:166`).
* `group_is_focused` (`src/win.c:202`-`:218`): same iteration, returns true if any
  window in the group satisfies `win_is_focused_raw`. `leader == 0` → false.
* Net effect with `track_leader=true`: when focus moves from window A to window B,
  every window sharing A's resolved leader and every window sharing B's resolved leader
  gets `win_on_factor_change` (and therefore `win_update_focused` +
  `win_update_opacity_rule` + `win_update_opacity_target`). All members of the active
  group end up `w->focused = true` via clause 6 → they are *never* inactive; but only
  `ps->active_win` itself is raw-focused, so the others get **1.0**, not
  `active-opacity`. Apps that set `WM_CLIENT_LEADER` (most GTK/Qt apps) therefore turn
  all of their windows fully opaque as soon as one of them is focused, unless an
  `opacity-rule` or `_NET_WM_WINDOW_OPACITY` overrides.

---

## 4. Client window detection; which window each property is read from

### 4.1 `find_client_win`

`src/win.c:1506`-`src/win.c:1531`:

```c
static xcb_window_t find_client_win(session_t *ps, xcb_window_t w) {
	if (wid_has_prop(ps, w, ps->atoms->aWM_STATE)) {
		return w;                                    // 1507-1509
	}
	xcb_query_tree_reply_t *reply = xcb_query_tree_reply(ps->c, xcb_query_tree(ps->c, w), NULL);
	if (!reply) return 0;
	xcb_window_t *children = xcb_query_tree_children(reply);
	int nchildren = xcb_query_tree_children_length(reply);
	xcb_window_t ret = 0;
	for (i = 0; i < nchildren; ++i) {
		if ((ret = find_client_win(ps, children[i]))) break;   // 1522-1525
	}
	free(reply);
	return ret;
}
```

Depth-first, first hit wins, unbounded depth. The marker is `WM_STATE`.
`wid_has_prop` (`src/common.h:494`-`:507`) is a zero-length
`xcb_get_property` with `XCB_GET_PROPERTY_TYPE_ANY`, testing existence only.

Comment in `win_recheck_client` (`src/win.c:1544`-`:1546`): "Always recursively look for
a window with WM_STATE, as Fluxbox sets override-redirect flags on all frame windows."
i.e. the recursion is not gated on override-redirect.

### 4.2 `win_recheck_client` and `win_mark_client`

`win_recheck_client` (`src/win.c:1539`, body quoted in §3.2) asserts
`ps->server_grabbed`, resets `wmwin`, finds the client (falling back to the toplevel
itself), unmarks a previous different client, and calls `win_mark_client`.

`win_mark_client` — `src/win.c:1437`-`:1482`:

```c
	w->client_win = client;                                       // 1438
	if (w->a.map_state != XCB_MAP_STATE_VIEWABLE) return;         // 1442-1444
	// select PropertyChange on the client window:
	xcb_change_window_attributes(ps->c, client, XCB_CW_EVENT_MASK,
	    (const uint32_t[]){determine_evmask(ps, client, WIN_EVMODE_CLIENT)});  // 1446-1449
	win_update_wintype(ps, w);                                    // 1455
	win_update_frame_extents(ps, w, client);                      // 1458
	if (ps->o.track_leader) { win_update_leader(ps, w); }         // 1461-1463
	win_update_name(ps, w);                                       // 1466
	win_update_class(ps, w);                                      // 1467
	win_update_role(ps, w);                                       // 1468
	win_on_factor_change(ps, w);                                  // 1471
	// client visual -> w->client_pictfmt
	w->client_pictfmt = x_get_pictform_for_visual(ps->c, r->visual);  // 1480
```

`win_unmark_client` (`src/win.c:1490`-`:1503`) sets `w->client_win = XCB_NONE` and
resets the client's event mask to `WIN_EVMODE_UNKNOWN`.

`WIN_FLAGS_CLIENT_STALE` (→ `win_recheck_client`, `src/win.c:655`-`:658`, handled
*before* property updates: "Check client first, because later property updates need
accurate client window information") is set by:

* `add_win_top`/`fill_win` initial setup (`src/win.c:1838`-`:1841` sets
  `WIN_FLAGS_CLIENT_STALE | SIZE_STALE | POSITION_STALE | PROPERTY_STALE | FACTOR_CHANGED`).
* `ev_reparent_notify` (`src/event.c:318`-`:323` for the old frame;
  `src/event.c:366`-`:373` for the new parent when the reparented window has
  `WM_STATE`).
* `ev_destroy_notify` when a client window is destroyed (`src/event.c:271`-`:275`).
* `ev_property_notify` on `WM_STATE` for a window that is not currently anyone's
  recorded client (`src/event.c:471`-`:488`) — this is how a freshly reparented i3
  client is picked up: the client gains `WM_STATE`, picom finds the enclosing managed
  frame with `find_managed_window_or_parent` and marks it client-stale.

### 4.3 Property-to-window mapping (client vs frame)

| Property | Read from | Citation |
|---|---|---|
| `WM_STATE` | probe on the toplevel and, recursively, every descendant | `src/win.c:1507`, `src/win.c:1522` |
| `_NET_WM_WINDOW_TYPE` | **client** (`w->client_win`) | `src/win.c:1412` `w->window_type = wid_get_prop_wintype(ps, w->client_win);` |
| `WM_CLASS` (`class_g`, `class_i`) | **client** | `win_update_class` at `src/win.c:1937`; bails out if `!w->client_win` (`src/win.c:1942`-`:1943`); reads `aWM_CLASS` at `src/win.c:1952` |
| `_NET_WM_NAME`, fallback `WM_NAME` | **client** | `win_update_name` at `src/win.c:874`; `if (!w->client_win) return 0;` at `src/win.c:878`-`:880`; `_NET_WM_NAME` at `src/win.c:882`, `WM_NAME` fallback at `src/win.c:887` |
| `WM_WINDOW_ROLE` | **client** | `win_update_role` at `src/win.c:910` |
| `_NET_WM_WINDOW_OPACITY` | **frame first**, then client if absent | `src/win.c:2125` (`w->base.id`), `src/win.c:2139` (`w->client_win`) |
| `_NET_FRAME_EXTENTS` | **client** (passed explicitly) | `win_update_frame_extents(ps, w, client)` at `src/win.c:1458`; `win_update_properties` passes `w->client_win` at `src/win.c:441`; body reads `x_get_prop(ps->c, client, a_NET_FRAME_EXTENTS, 4, XCB_ATOM_CARDINAL, 32)` at `src/win.c:2145`-`:2147` |
| `WM_TRANSIENT_FOR` | **client** | `src/win.c:1890`-`:1892` |
| `WM_CLIENT_LEADER` | **client** | `src/win.c:1895`-`:1897` |
| `_COMPTON_SHADOW` | **frame** (`w->base.id`); doc: "The property must be set on the outermost window, usually the WM frame." | `src/win.c:1120`-`:1121`, `src/event.c:544`-`:550` uses `find_managed_win` |
| `_NET_WM_STATE` / `_NET_WM_STATE_FULLSCREEN` | **client** | `win_is_fullscreen` → `win_is_fullscreen_xcb(ps->c, ps->atoms, w->client_win)` (`src/win.c:2942`-`:2943`) |
| shape (bounding) | **frame** | `win_bounding_shaped(ps, w->base.id)` (`src/win.c:2051`) |
| visual/pict format | frame → `w->pictfmt`; client → `w->client_pictfmt` | `src/win.c:1480` |
| arbitrary c2 property conditions | `@` → client, no `@` → frame | `src/c2.c:1323`, `src/c2.c:603`-`:605` |

**`_GTK_FRAME_EXTENTS` is not a first-class property in this code.** It is not in
`ATOM_LIST1`/`ATOM_LIST2` (`src/atom.h:11`-`:46`) and appears nowhere in `src/`. In
`picom.conf` it is used only as a c2 condition (`"_GTK_FRAME_EXTENTS@:c"` in
`blur-background-exclude`), which goes through the generic path: the atom is interned
and registered in `ps->track_atom_lst` at parse time (`src/c2.c:1031`-`:1041`), a
PropertyNotify for it sets `WIN_FLAGS_FACTOR_CHANGED` (`src/event.c:562`-`:576`), and
the value is fetched from `w->client_win` because of the `@` (`src/c2.c:1323`). It has
**no** effect on frame extents, opacity, or focus.

`_NET_FRAME_EXTENTS` handling detail (`src/win.c:2145`-`:2170`): requires exactly 4
items, rejects any value `> INT_MAX` with a warning and zeroes all four
("Your window manager sets a absurd _NET_FRAME_EXTENTS value").

---

## 5. Window type mapping

### 5.1 The enum and the string table

```c
typedef enum {
	WINTYPE_UNKNOWN,  WINTYPE_DESKTOP, WINTYPE_DOCK,   WINTYPE_TOOLBAR,
	WINTYPE_MENU,     WINTYPE_UTILITY, WINTYPE_SPLASH, WINTYPE_DIALOG,
	WINTYPE_NORMAL,   WINTYPE_DROPDOWN_MENU, WINTYPE_POPUP_MENU,
	WINTYPE_TOOLTIP,  WINTYPE_NOTIFICATION, WINTYPE_COMBO, WINTYPE_DND,
	NUM_WINTYPES
} wintype_t;
```
(`src/win_defs.h:4`-`:21`.)

```c
/// Name strings for window types.
const char *const WINTYPES[NUM_WINTYPES] = {
    "unknown",    "desktop", "dock",         "toolbar", "menu",
    "utility",    "splash",  "dialog",       "normal",  "dropdown_menu",
    "popup_menu", "tooltip", "notification", "combo",   "dnd",
};
```
(`src/picom.c:74`-`:79`; declared `src/common.h:381`.) These are the strings the c2
`window_type` predicate compares against (`src/c2.c:1441`-`:1442`) and the names used
for per-wintype config sections.

Atom table: `ps->atoms_wintypes[WINTYPE_UNKNOWN] = 0;` then
`_NET_WM_WINDOW_TYPE_<X>` for each of the other 14, in enum order
(`src/picom.c:1819`-`:1836`).

### 5.2 Reading the property

`wid_get_prop_wintype` — `src/win.c:952`-`:967`:

```c
	winprop_t prop = x_get_prop(ps->c, wid, ps->atoms->a_NET_WM_WINDOW_TYPE, 32L, XCB_ATOM_ATOM, 32);
	for (unsigned i = 0; i < prop.nitems; ++i) {
		for (wintype_t j = 1; j < NUM_WINTYPES; ++j) {
			if (ps->atoms_wintypes[j] == (xcb_atom_t)prop.p32[i]) {
				free_winprop(&prop);
				return j;
			}
		}
	}
	free_winprop(&prop);
	return WINTYPE_UNKNOWN;
```

* Up to 32 atoms are fetched; the **first atom in the property's own order** that
  matches any known type wins (outer loop over the property, inner over the table) —
  i.e. the client's stated preference order is respected, which is EWMH-correct.
* `j` starts at **1**, skipping `WINTYPE_UNKNOWN` (whose atom is 0).
* No match / no property → `WINTYPE_UNKNOWN`.

### 5.3 The override for a missing property

`win_update_wintype` — `src/win.c:1408`-`:1428`:

```c
void win_update_wintype(session_t *ps, struct managed_win *w) {
	const wintype_t wtype_old = w->window_type;
	w->window_type = wid_get_prop_wintype(ps, w->client_win);      // 1412

	// Conform to EWMH standard, if _NET_WM_WINDOW_TYPE is not present, take
	// override-redirect windows or windows without WM_TRANSIENT_FOR as
	// _NET_WM_WINDOW_TYPE_NORMAL, otherwise as _NET_WM_WINDOW_TYPE_DIALOG.
	if (WINTYPE_UNKNOWN == w->window_type) {
		if (w->a.override_redirect ||
		    !wid_has_prop(ps, w->client_win, ps->atoms->aWM_TRANSIENT_FOR))
			w->window_type = WINTYPE_NORMAL;                // 1418-1420
		else
			w->window_type = WINTYPE_DIALOG;                // 1421-1422
	}
	if (w->window_type != wtype_old) {
		win_on_factor_change(ps, w);                            // 1425-1427  (guard at 1425)
	}
}
```

So:

* Property present and recognized → that type.
* Property missing/unrecognized **and** (override-redirect **or** no `WM_TRANSIENT_FOR`
  on the client) → `WINTYPE_NORMAL`.
* Property missing/unrecognized **and** not override-redirect **and** `WM_TRANSIENT_FOR`
  present on the client → `WINTYPE_DIALOG`.
* `WINTYPE_UNKNOWN` is therefore **never** the final value of `w->window_type` once
  `win_update_wintype` has run — it only exists as the initial field value
  (`.window_type = WINTYPE_UNKNOWN`, `src/win.c:1704`) for windows that have not yet
  been marked with a client. This matters: the `nofocus_type` list includes
  `WINTYPE_UNKNOWN` (`src/config.c:399`) but that entry is effectively unreachable
  post-initialization, and `window_type = 'unknown'` in a c2 rule will essentially never
  match a settled window.
* Note there is **no** "no client window" special case here; the type is always read
  from `w->client_win`, which for a clientless toplevel equals `w->base.id`
  (`src/win.c:1554`). An override-redirect popup with no `_NET_WM_WINDOW_TYPE` therefore
  becomes `WINTYPE_NORMAL` (not `UNKNOWN`) — and since `NORMAL`'s `focus` default is
  `false`, it would be a candidate for `inactive-opacity` were it not for
  `mark-ovredir-focused=true` forcing `w->focused = true` (§3.2).
* `win_update_wintype` is called from `win_mark_client` (`src/win.c:1455`) and from
  `win_update_properties` when `_NET_WM_WINDOW_TYPE` is stale (`src/win.c:430`-`:432`);
  the PropertyNotify path uses `find_toplevel(ps, ev->window)`, i.e. it listens on the
  **client** (`src/event.c:490`-`:497`, with the comment "God knows why this would
  happen, but there are always some stupid applications. (#144)").

### 5.4 Unrelated fork quirk worth flagging

`is_transient` (`src/win.c:181`-`:187`) is used only for picking the *animation*, but
it has a degenerate first clause:

```c
static inline bool is_transient(session_t *ps, const struct managed_win *w) {
	return
		(w->window_type < WINTYPE_NORMAL || w->window_type > WINTYPE_NORMAL)
		||
		((w->window_type != WINTYPE_TOOLTIP)
		 && wid_has_prop(ps, w->client_win, ps->atoms->aWM_TRANSIENT_FOR));
}
```

`(t < NORMAL || t > NORMAL)` is just `t != WINTYPE_NORMAL`, so *every* non-normal window
is "transient" for animation purposes (this is commit `893a4e8 fix opening of transient
windows`). It has no bearing on opacity or focus.

---

## 6. Group / leader semantics

### 6.1 Reading the leader

`win_update_leader` — `src/win.c:1886`-`:1904`:

```c
void win_update_leader(session_t *ps, struct managed_win *w) {
	xcb_window_t leader = XCB_NONE;
	// Read the leader properties
	if (ps->o.detect_transient && !leader) {
		leader = wid_get_prop_window(ps->c, w->client_win, ps->atoms->aWM_TRANSIENT_FOR);
	}
	if (ps->o.detect_client_leader && !leader) {
		leader = wid_get_prop_window(ps->c, w->client_win, ps->atoms->aWM_CLIENT_LEADER);
	}
	win_set_leader(ps, w, leader);
}
```

* Both reads are from the **client** window.
* `WM_TRANSIENT_FOR` takes precedence over `WM_CLIENT_LEADER`; the second read only
  happens if the first yielded `XCB_NONE`.
* `detect-transient` gates the first, `detect-client-leader` the second. With both
  false, `win_update_leader` is never even called (`win_mark_client` guards it with
  `if (ps->o.track_leader)`, `src/win.c:1461`-`:1463`; `win_update_properties` calls it
  unguarded at `src/win.c:469`-`:471`, but only when the `WM_CLIENT_LEADER`/
  `WM_TRANSIENT_FOR` stale bit is set, and `ev_property_notify` only sets those bits
  when the corresponding option is on — `src/event.c:552`-`:559`:
  `if ((ps->o.detect_transient && aWM_TRANSIENT_FOR == ev->atom) || (ps->o.detect_client_leader && aWM_CLIENT_LEADER == ev->atom))`).

### 6.2 `win_set_leader` and cache invalidation

`src/win.c:1857`-`:1881`:

```c
static inline void win_set_leader(session_t *ps, struct managed_win *w, xcb_window_t nleader) {
	if (w->leader != nleader) {
		xcb_window_t cache_leader_old = win_get_leader(ps, w);      // 1860
		w->leader = nleader;
		// Forcefully do this to deal with the case when a child window
		// gets mapped before parent, or when the window is a waypoint
		clear_cache_win_leaders(ps);                                // 1866
		xcb_window_t cache_leader = win_get_leader(ps, w);          // 1870
		if (win_is_focused_raw(ps, w) && cache_leader_old != cache_leader) {
			ps->active_leader = cache_leader;
			group_on_factor_change(ps, cache_leader_old);
			group_on_factor_change(ps, cache_leader);           // 1871-1877
		}
		win_on_factor_change(ps, w);                                // 1880
	}
}
```

* Early-out when the raw leader is unchanged — nothing at all happens, not even a
  factor change.
* `clear_cache_win_leaders` (`src/win.c:101`-`:105`) nukes `cache_leader` for **every**
  window in the stack (`win_stack_foreach_managed`), because one window's leader change
  can alter the resolved leader of any chain that passes through it.
* `ps->active_leader` is only ever written here and in `win_on_focus_change`
  (`src/win.c:1984`, `src/win.c:1992`). Initialized via the session defaults
  (`src/common.h` field, zero).

### 6.3 `win_get_leader_raw` — resolution and cycle handling

`src/win.c:1909`-`:1931`:

```c
static xcb_window_t win_get_leader_raw(session_t *ps, struct managed_win *w, int recursions) {
	// Rebuild the cache if needed
	if (!w->cache_leader && (w->client_win || w->leader)) {
		// Leader defaults to client window
		if (!(w->cache_leader = w->leader))
			w->cache_leader = w->client_win;                    // 1913-1915
		// If the leader of this window isn't itself, look for its ancestors
		if (w->cache_leader && w->cache_leader != w->client_win) {
			auto wp = find_toplevel(ps, w->cache_leader);       // 1919
			if (wp) {
				// Dead loop?
				if (recursions > WIN_GET_LEADER_MAX_RECURSION)
					return XCB_NONE;                    // 1921-1923
				w->cache_leader = win_get_leader_raw(ps, wp, recursions + 1);
			}
		}
	}
	return w->cache_leader;
}
```

* Public entry point: `win_get_leader(ps, w)` = `win_get_leader_raw(ps, w, 0)`
  (`src/win.c:115`-`:117`, `static inline`).
* **Resolution rule**: the leader is `w->leader` if set, else `w->client_win`
  (a window with no `WM_TRANSIENT_FOR`/`WM_CLIENT_LEADER` is its own group, keyed by its
  client window id). If the leader id belongs to another *managed* window (looked up by
  `find_toplevel`, i.e. matching that window's `client_win`), the chain is followed to
  that window's leader, transitively — so a group resolves to the id of the topmost
  ancestor in the transient/leader chain.
* If the leader id is **not** a known managed window's client (`find_toplevel` returns
  NULL), the chain stops and the raw leader id is used as the group key. This is why
  `clear_cache_win_leaders` is "forcefully" done on any change: a child mapped before
  its parent would otherwise cache a truncated chain.
* **Cycle handling**: `WIN_GET_LEADER_MAX_RECURSION = 20` (`src/win.c:49`). On exceeding
  it the function returns `XCB_NONE` *without* writing the cache — but the caller one
  level up assigns that `XCB_NONE` into its own `w->cache_leader`
  (`src/win.c:1925`), so the intermediate windows end up cached as "no leader", and
  because `cache_leader == 0` is also the "cache empty" sentinel
  (`if (!w->cache_leader && ...)` at `src/win.c:1911`), such windows will be recomputed
  on every subsequent `win_get_leader` call. A cyclic group is thus treated as
  leaderless, and `group_on_factor_change` / `group_is_focused` return immediately for
  leader 0 (`src/win.c:164`, `src/win.c:203`).
* Cache field: `xcb_window_t cache_leader;` "Cached topmost window ID of the window."
  (`src/win.h:220`-`:221`), initialized `XCB_NONE` (`src/win.c:1703`).
* Cache invalidation points: `clear_cache_win_leaders` from `win_set_leader`
  (`src/win.c:1866`) — the **only** invalidation. It is *not* cleared on
  `win_unmark_client`, on destroy, or on re-parent, so a stale `cache_leader` can
  outlive the window it pointed at until the next leader change anywhere. Reimplement
  this faithfully if bug-compatibility matters.

### 6.4 Group focus predicates

* `group_is_focused(ps, leader)` (`src/win.c:202`-`:218`) — "Return whether a window
  group is really focused": any managed window with the same resolved leader satisfying
  `win_is_focused_raw`.
* `group_on_factor_change(ps, leader)` (`src/win.c:163`-`:180`) — run
  `win_on_factor_change` on every managed window with that resolved leader.
* Both iterate the whole `ps->windows` hash and both `return`/`false` immediately for
  `leader == 0`.

---

## 7. Compact reimplementation checklist

1. Per-window state: `client_win`, `window_type`, `wmwin`, `leader`, `cache_leader`,
   `focused`, `opacity`, `opacity_target`, `opacity_target_old`, `has_opacity_prop`,
   `opacity_prop`, `opacity_is_set`, `opacity_set`, `state` (`WSTATE_*`), `map_state`.
   Session state: `active_win` (a *toplevel*), `active_leader`.
2. `focused = raw_focused || wintype_focus[type] || (mark_wmwin && wmwin) ||
   (mark_ovredir && id == client_win && !wmwin) || (viewable && focus_exclude_match) ||
   (track_leader && active_leader && leader_of(w) == active_leader)`.
3. `opacity_target =` 0 if not mapped; else first of: opacity property (frame then
   client), opacity-rule value/100, wintype opacity (if not NaN),
   `active_opacity` if `raw_focused`, `inactive_opacity` if `!focused`, else 1.0; then
   if `inactive_opacity_override && !focused` force `inactive_opacity`.
4. `raw_focused(w) := map_state == VIEWABLE && active_win == w`. c2's `focused`
   predicate is `raw_focused`, **not** `focused`.
5. Focus source: read `_NET_ACTIVE_WINDOW` on root; resolve via
   exact-toplevel → `client_win` reverse lookup → X-tree parent walk; never unfocus,
   only replace; on replacement run the factor-change pipeline on the old and new
   active window plus both leader groups.
6. Factor-change pipeline order (must be preserved): `win_update_focused` →
   shadow/blur/rounded → `mode` → `win_update_opacity_rule` → unredir-exclude →
   `fade_excluded` → `win_update_opacity_target`.
7. Fade: per 10 ms step, ±0.04, clamped toward the target; skip entirely when
   fade-excluded or unredirected; snap to target when a geometry animation finishes.
8. Options that are inert in this fork: `detect-client-opacity` (no observable effect,
   §1.4), `frame-opacity` (does not exist, §0), `ANIM_FADE` (never set, §1.1).
