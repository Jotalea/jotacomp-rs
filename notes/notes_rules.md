# Rule / condition language (`src/c2.c`) — exact behavior

Reference: this repo at branch `rewrite`, commit `8abeacf`. Every claim below is cited as
`file:line`. Read-only notes; nothing in `src/` was modified.

Scope: only the rule strings actually used by `picom.conf` are documented in depth, but the
grammar rules that produce them are documented exactly.

`picom.conf` rule lists (all of them, for reference):

| Option | Lines | Rules |
|---|---|---|
| `fade-exclude` | `picom.conf:17-20` | `class_g = 'slop'`, `name = 'slop'` |
| `animation-exclude` | `picom.conf:34-37` | `class_g = 'Polybar'`, `class_g = 'slop'` |
| `opacity-rule` | `picom.conf:46-51` | `90:class_g = 'code' && focused`, `80:class_g = 'code' && !focused` |
| `focus-exclude` | `picom.conf:53-57` | `class_g = 'Polybar'`, `class_g = 'slop'`, `name = 'slop'` |
| `shadow-exclude` | `picom.conf:67-72` | `class_g = 'Polybar'`, `_NET_WM_STATE@:32a *= '_NET_WM_STATE_HIDDEN'`, `class_g = 'slop'`, `name = 'slop'` |
| `rounded-corners-exclude` | `picom.conf:78-83` | `class_g = 'Polybar'`, `class_g = 'rofi'`, `window_type = 'dock'`, `window_type = 'desktop'` |
| `blur-background-exclude` | `picom.conf:96-99` | `class_g = 'slop'`, `_GTK_FRAME_EXTENTS@:c` |
| `unredir-if-possible-exclude` | `picom.conf:112-115` | `class_g = 'slop'`, `name = 'slop'` |

> `shadow = false` (`picom.conf:62`), so `shadow-exclude` never changes what is drawn — **but
> it is still parsed and post-processed** (`picom.c:1840`), which is what puts `_NET_WM_STATE`
> into the tracked-atom list and therefore makes `_NET_WM_STATE` changes trigger full rule
> re-evaluation on every window. See §5.

---

## 0. What this fork does *not* have (the prompt assumes newer picom)

This tree is an older picom (c2.c is 1701 lines, `src/c2.c:1-1701`). Name mapping:

* **No `C2_L_FLAG_IGNORECASE`.** Ignore-case is a single bit `bool match_ignorecase : 1`
  (`c2.c:100`), set by the `?` flag character in `c2_parse_op` (`c2.c:773-777`).
* **No `c2_state`.** Property tracking is a plain linked list `ps->track_atom_lst`
  (`common.h:373`, type `latom_t`), built in `c2_l_postprocess` (`c2.c:1029-1043`) and consumed
  in `ev_property_notify` (`event.c:562-577`).
* **No `C2_L_TCLIENT` / `C2_L_TFRAME` target flags.** Client-vs-frame is the single bool
  `tgt_onframe` (`c2.c:103`), consumed at `c2.c:1323`. See §4 — the field name is inverted
  relative to its meaning.
* **No `w->invert_color_force` and no `invert-color` rule list** in this fork: `grep` finds
  `invert_color` only as a GLSL uniform name (`common.h:113-114,123`) and `invert_color_force`
  only in dead D-Bus code paths (`dbus.c:977,1075-1079`) that do not correspond to a
  `struct managed_win` field. Do not implement it.
* `C2_B_OXOR` exists in the enum (`c2.c:67`) but **no syntax produces it** — `c2_parse_grp`
  only recognizes `&&` and `||` (`c2.c:448-460`). Dead branch.
* PCRE (`~=`) is compile-time optional (`c2.c:19-23, 1057-1091`) and unused by this config.

---

## 1. Grammar

### 1.1 Top-level dispatch

`c2_parse` (`c2.c:338-376`):

1. `if (strlen(pattern) >= 2 && ':' == pattern[1])` → **legacy parser** `c2_parse_legacy`
   (`c2.c:346-347`, parser at `c2.c:948-1006`). None of our rules hit this (second character is
   never `:`), but a reimplementation must keep the check: e.g. a hypothetical rule `n:e:foo`
   would go down the legacy path.
2. Otherwise → `c2_parse_grp(pattern, 0, &result, 0)` (`c2.c:349`).
3. On success a `c2_lptr_t` node is allocated and **prepended** to the list head
   (`c2.c:363-366`: `plptr->next = *pcondlst; *pcondlst = plptr;`). `data` is the user data
   (the opacity value for opacity rules, `NULL` otherwise).

Parse failure of an exclude-list rule calls `exit(1)` (`config.c:382-383`); failure of an
opacity rule also `exit(1)` (`config_libconfig.c:149-152`).

### 1.2 List order (important for `opacity-rule`)

`parse_cfg_condlst` and `parse_cfg_condlst_opct` both iterate the libconfig array
**backwards**: `int i = config_setting_length(setting); while (i--) ... _get_string_elem(setting, i)`
(`config_libconfig.c:126-129` and `config_libconfig.c:147-152`). Combined with the prepend in
`c2_parse` (`c2.c:363-366`), the resulting linked list is in **config-file order**: the head of
the list is the *first* entry written in `picom.conf`.

`c2_match` walks head→tail and returns on the first match (`c2.c:1674-1682`). Therefore:

> **The first rule in config-file order that matches wins.**

### 1.3 Leaf structure (`c2_l_t`, `c2.c:83-152`)

A leaf is: optional negation, target name, optional `@`, optional `[index]`, optional
`:FORMAT TYPE`, optional negation, optional match-qualifier, optional `?` flag, operator,
pattern. Defaults from `C2_L_INIT` (`c2.c:155-161`): `neg=false`, `op=C2_L_OEXISTS`,
`match=C2_L_MEXACT`, `match_ignorecase=false`, `tgt_onframe=false`, `predef=C2_L_PUNDEFINED`,
`index=0`, `type=C2_L_TUNDEFINED`, `format=0`, `ptntype=C2_L_PTUNDEFINED`.

### 1.4 Target parsing — `c2_parse_target` (`c2.c:562-742`)

* Leading `!`s: each toggles `pleaf->neg` (`c2.c:571-575`), spaces skipped between them.
* Target name characters: `isalnum || '_' || '.'` (`c2.c:579-583`). Empty name → error
  (`c2.c:584-586`).
* The name is compared with `strcmp` against the `C2_PREDEFS` table (`c2.c:590-598`); an exact
  hit sets `predef`, `type` and `format` from the table (`c2.c:184-209`). The comparison is
  **case-sensitive and exact**, so `Class_g` is not a predefined target (it becomes a property
  name).
* `@` (after optional spaces) → `tgt_onframe = true` (`c2.c:603-607`).
* `[N]` / `[*]` → `index`; `-1` for `*` (`c2.c:610-648`). Forbidden on predefined targets
  (`c2.c:611-613`). Absent ⇒ `index` stays `0`.
* `:` introduces optional `FORMAT` then the mandatory `TYPE` letter (`c2.c:651-725`):
  * format = `strtol(..., 0)` (base 0) if digits present (`c2.c:658-666`).
  * type letters (`c2.c:670-677`): `w`→`C2_L_TWINDOW`, `d`→`C2_L_TDRAWABLE`,
    `c`→`C2_L_TCARDINAL`, `s`→`C2_L_TSTRING`, `a`→`C2_L_TATOM`. Anything else is a parse error
    (so `:` **must** be followed by a type letter).
  * On a predefined target the type/format are ignored with a warning (`c2.c:680-682`,
    `c2.c:708-711`).
  * Default format when none given (`c2.c:696-704`): `TWINDOW`/`TDRAWABLE`/`TATOM` → 32,
    `TSTRING` → 8, **`TCARDINAL` → left at 0** (not in the switch). This matters for
    `_GTK_FRAME_EXTENTS@:c`; see §1.8.
* No type determinable ⇒ error (`c2.c:727-729`). Format must be 0/8/16/32 (`c2.c:734-736`).

### 1.5 Operator parsing — `c2_parse_op` (`c2.c:747-808`)

Order is fixed: negations, then match-qualifier, then flags, then operator.

* More `!`s here also toggle `pleaf->neg` (`c2.c:752-756`).
* Match qualifier, exactly one character (`c2.c:759-770`):
  * *(nothing)* → `C2_L_MEXACT`
  * `*` → `C2_L_MCONTAINS`
  * `^` → `C2_L_MSTART`
  * `%` → `C2_L_MWILDCARD` (fnmatch)
  * `~` → `C2_L_MPCRE`
* `?` (may repeat) → `match_ignorecase = true` (`c2.c:773-777`).
* Operator (`c2.c:780-797`): `=` → `C2_L_OEQ`, `>` → `OGT`, `>=` → `OGTEQ`, `<` → `OLT`,
  `<=` → `OLTEQ`. **No operator at all leaves `op == C2_L_OEXISTS`** (the `C2_L_INIT` default).
* A qualifier or `?` with a non-`=` operator is a parse error (`c2.c:800-802`).

So for our rules: `=` means `C2_L_OEQ` + `C2_L_MEXACT`; `*=` means `C2_L_OEQ` +
`C2_L_MCONTAINS`; `~=` would mean `C2_L_OEQ` + `C2_L_MPCRE`. Case sensitivity is **on** unless
`?` is written (`?=`, `*?=`, …). None of our rules use `?`, so all string comparisons in this
config are **case-sensitive**.

### 1.6 Pattern parsing — `c2_parse_pattern` (`c2.c:813-943`)

* If `op == C2_L_OEXISTS` (falsy `op` value 0) the function returns immediately: **an exists
  leaf has no pattern** (`c2.c:817-819`).
* `true` / `false` (word-delimited via `strcmp_wd`, `c2.c:234-244`) → `C2_L_PTINT` 1/0.
* Otherwise `strtol(..., 0)` → `C2_L_PTINT` (base 0: `0x…` hex, leading `0` octal).
* Otherwise a string: optional deprecated `r` raw prefix (`c2.c:846-854`), then a `'` or `"`
  delimiter (`c2.c:857-861`); the closing delimiter must match the opening one. Escapes
  (non-raw): `\\ \' \" \a \b \f \n \r \t \v` and `\oNN` (octal, 2 digits) / `\xNN` (hex, 2
  digits) (`c2.c:876-902`). Unterminated string → error (`c2.c:907-908`).
* Type compatibility (`c2.c:921-926`): string pattern is allowed only with `TSTRING` or
  `TATOM`; int pattern only with `TCARDINAL`/`TWINDOW`/`TDRAWABLE`. Int patterns may not carry
  a match qualifier or `?` (`c2.c:928-932`); string patterns may not use `< > <= >=`
  (`c2.c:934-937`).

### 1.7 `*=` semantics (substring) and the atom-list trap

Matching happens in `c2_match_once_leaf`, string branch (`c2.c:1431-1584`). For
`C2_L_MCONTAINS` with `OEQ`:

```
case C2_L_MCONTAINS:
    if (pleaf->match_ignorecase) res = strcasestr(tgt, pleaf->ptnstr);
    else                          res = strstr(tgt, pleaf->ptnstr);
```
(`c2.c:1527-1533`) — plain C substring test, `res` is `(bool)(pointer != NULL)`.

When there are several targets the loop ORs them and short-circuits on the first true
(`c2.c:1514-1568`). **But the number of targets depends on `index`:**

```
ntargets = (pleaf->index < 0 ? prop.nitems : min2(prop.nitems, 1));
```
(`c2.c:1465`, and identically `c2.c:1388` for the integer branch).

`index < 0` happens **only** when `[*]` was written. So:

> ### `_NET_WM_STATE@:32a *= '_NET_WM_STATE_HIDDEN'` matches only the FIRST atom
>
> The rule as written in `picom.conf:69` has **no `[*]`**, so `index == 0`, `word_count == 1`
> (`c2.c:1456-1460`), the property is fetched with `offset=0, length=1` (`c2.c:1461-1463`) and
> `ntargets = min2(nitems, 1) = 1`. Only `_NET_WM_STATE[0]` is converted to a name and
> substring-tested. It is **not** "any element contains". The man page's own idiom for the
> any-element form is `_NET_WM_STATE@[*]:a = "_NET_WM_STATE_HIDDEN"`
> (`man/picom.1.asciidoc:332`, and the `*?=` variant at `man/picom.1.asciidoc:335`).
>
> Practical consequence: a window whose `_NET_WM_STATE` is
> `[_NET_WM_STATE_FOCUSED, _NET_WM_STATE_HIDDEN]` does **not** match. Reimplement this exactly
> (fetch one 32-bit word at offset 0) if 1:1 parity with the C is required.

Atoms → names (`c2.c:1454-1483`): for `type == C2_L_TATOM` the property is read as
`XCB_ATOM_ATOM` (see `c2_get_atom_type`, `c2.c:1302-1312`), each value is cast to
`xcb_atom_t`, and if nonzero resolved with `xcb_get_atom_name` + `strndup` of
`xcb_get_atom_name_name` / `..._length` (`c2.c:1470-1481`). A zero atom or a failed reply
leaves that target `NULL`, which makes the whole leaf error out (`c2.c:1505-1509`).

Non-atom string targets instead use `wid_get_text_prop` (`c2.c:1488`, impl `x.c:115-…`), which
requires the property type to be `STRING`, `UTF8_STRING` or `C_STRING` and format 8
(`x.c:123-138`) and splits on NUL bytes (`x.c:155-159`).

### 1.8 `@:32a` and `@:c` concretely

`_NET_WM_STATE@:32a *= '_NET_WM_STATE_HIDDEN'`:
`tgt="_NET_WM_STATE"`, `tgt_onframe=true` (⇒ client window, §4), `index=0`, `format=32`,
`type=C2_L_TATOM`, `op=C2_L_OEQ`, `match=C2_L_MCONTAINS`, `ptnstr="_NET_WM_STATE_HIDDEN"`,
`ptntype=C2_L_PTSTRING`.

`_GTK_FRAME_EXTENTS@:c` (`picom.conf:98`):
`tgt="_GTK_FRAME_EXTENTS"`, `tgt_onframe=true`, `index=0`, `type=C2_L_TCARDINAL`, and
**`format == 0`** because `TCARDINAL` is absent from the default-format switch
(`c2.c:696-704`) and the `if (pleaf->format && …)` validity check at `c2.c:734` is skipped for
0. No operator ⇒ `op == C2_L_OEXISTS`; `c2_parse_pattern` returns at once (`c2.c:817-819`), so
`ptntype` is still undefined at parse time and is filled in by post-processing:

```
if (C2_L_OEXISTS == pleaf->op && !pleaf->ptntype)
    pleaf->ptntype = (C2_L_TSTRING == pleaf->type ? C2_L_PTSTRING : C2_L_PTINT);
```
(`c2.c:1015-1017`) ⇒ `C2_L_PTINT`, i.e. the integer branch of `c2_match_once_leaf`.

Evaluation (`c2.c:1377-1397`): one 32-bit-word fetch at offset 0 via
`x_get_prop_with_offset(c, wid, atom, 0, 1, XCB_ATOM_CARDINAL, 0)`.
Because `rformat == 0`, `x.c:56` (`(!rformat || r->format == rformat)`) accepts **any** format
8/16/32 — but `rtype` is `XCB_ATOM_CARDINAL` (`c2.c:1303`), and `x.c:55` requires
`r->type == rtype`. So this is a **type-filtered existence test**: the property must exist
*and* be of type `CARDINAL`. Then:

```
case C2_L_OEXISTS:
    res = (pleaf->predef != C2_L_PUNDEFINED ? tgt : true);
```
(`c2.c:1408-1410`) — for a *property* target (`predef == PUNDEFINED`) the result is
unconditionally `true`, i.e. **the value is irrelevant**; for a *predefined* target the exists
operator means "value != 0" (matching `man/picom.1.asciidoc:312`).

If the property is missing, `ntargets == 0`, `targets` stays `NULL` and `*perr` is never
cleared (`c2.c:1388-1395`), so `goto fail_int` (`c2.c:1399-1401`) and the leaf errors. For
`OEXISTS` leaves the error is swallowed and turned into `false`:

```
if (C2_L_OEXISTS == pleaf->op && error) { result = false; error = false; }
```
(`c2.c:1638-1642`).

### 1.9 `!` and `&&` — parsing and precedence (`c2_parse_grp`, `c2.c:396-557`)

* Whitespace is skipped freely (`c2.c:431-432`, plus `C2H_SKIP_SPACES` at `c2.c:385-389`).
* `!` is only legal where an element is expected (`next_expected`); each `!` toggles a pending
  `neg` flag (`c2.c:439-445`), so `!!x` ≡ `x`. When the element is finally parsed, `neg` is
  applied to that element's `neg` bit — branch or leaf (`c2.c:514-520`). A leading `!` before a
  leaf may equivalently be consumed by `c2_parse_target`/`c2_parse_op`; all three toggle the
  same bit.
* `&&` / `||` only where an element is *not* expected (`c2.c:448-463`); a single `&` or `|` is
  "Illegal logical operator".
* `(` … `)` recurse with `level+1`, max depth `C2_MAX_LEVELS = 10` (`c2.c:42`, `c2.c:397-399`).
* Precedence: `c2h_b_opp` gives `&&` = 2, `||` = 1 (`c2.c:279-289`); comparison via
  `c2h_b_opcmp` (`c2.c:299-301`). **Associativity is left-to-right** and only two precedence
  levels are supported by design (comment at `c2.c:406-410`); the shift/reduce is the
  two-element window at `c2.c:472-490`. Final reduce at `c2.c:536-543`.
* Errors: empty group (`c2.c:534-535`), trailing operator (`c2.c:536-537`), stray characters
  (`c2.c:528-531`).

For `class_g = 'code' && !focused` the tree is
`AND( leaf(class_g == "code"), leaf(focused, neg=true) )`.

### 1.10 Evaluation of a tree — `c2_match_once` (`c2.c:1594-1661`)

```
bool result = false; bool error = true;
… branch: AND/OR/XOR of recursive calls (error = false) …
… leaf:  c2_match_once_leaf(...) …
if (C2_L_OEXISTS == pleaf->op && error) { result = false; error = false; }
if (error) result = false;
if (cond.isbranch ? cond.b->neg : cond.l->neg) result = !result;
```

Two consequences to reproduce exactly:

1. `&&`/`||` are evaluated with C short-circuit semantics (`c2.c:1608-1615`), so a
   right-hand-side property fetch is skipped when the left side already decides. (X round-trips
   are therefore order-dependent, but observable behavior is not.)
2. **Negation is applied *after* the error clamp** (`c2.c:1654-1658`). So an *errored* negated
   leaf yields `true`. E.g. `!class_g = 'x'` is true for a window whose `class_general` is
   `NULL`. No rule in this config relies on it, but a reimplementation that folds negation into
   the comparison will diverge.

`c2_match` (`c2.c:1670-1683`) asserts `ps->server_grabbed` — all rule evaluation happens inside
the grabbed critical section of `handle_pending_updates` (`picom.c:1393-1443`).

---

## 2. Predefined targets

Table `C2_PREDEFS` (`c2.c:184-209`). The ones we need:

| Name | `predef` | `type` | `format` |
|---|---|---|---|
| `focused` | `C2_L_PFOCUSED` | `C2_L_TCARDINAL` | 0 (`c2.c:198`) |
| `window_type` | `C2_L_PWINDOWTYPE` | `C2_L_TSTRING` | 0 (`c2.c:203`) |
| `name` | `C2_L_PNAME` | `C2_L_TSTRING` | 0 (`c2.c:205`) |
| `class_g` | `C2_L_PCLASSG` | `C2_L_TSTRING` | 0 (`c2.c:206`) |
| `class_i` | `C2_L_PCLASSI` | `C2_L_TSTRING` | 0 (`c2.c:207`) |

Fields read (string branch, `c2.c:1439-1452`):

```
case C2_L_PWINDOWTYPE: predef_target = WINTYPES[w->window_type];
case C2_L_PNAME:       predef_target = w->name;
case C2_L_PCLASSG:     predef_target = w->class_general;
case C2_L_PCLASSI:     predef_target = w->class_instance;
case C2_L_PROLE:       predef_target = w->role;
```
`ntargets = 1`. Note predefined targets ignore `tgt_onframe` entirely — they read cached
`struct managed_win` fields, not live properties, so `class_g@` ≡ `class_g`.

### 2.1 `class_g` vs `class_i` — which `WM_CLASS` element

`win_update_class` (`win.c:1937-1970`):

* Returns `false` immediately if `w->client_win == 0` (`win.c:1942-1943`).
* **Frees and NULLs both** `class_instance` and `class_general` *before* the fetch
  (`win.c:1946-1949`), then `wid_get_text_prop(ps, w->client_win, aWM_CLASS, …)`
  (`win.c:1952`); on failure it returns `false` with both fields left `NULL`.
* `w->class_instance = strdup(strlst[0])` (`win.c:1957`) — **`WM_CLASS[0]` = instance**.
* `w->class_general = strdup(strlst[1])` only `if (nstr > 1)` (`win.c:1959-1961`) —
  **`WM_CLASS[1]` = general class**; stays `NULL` for a single-element `WM_CLASS`.

Matches the man page (`man/picom.1.asciidoc:298`: `class_g` = `WM_CLASS[1]`, `class_i` =
`WM_CLASS[0]`). So `class_g = 'Polybar'`/`'slop'`/`'rofi'`/`'code'` compare `strcmp` against
`WM_CLASS[1]`, case-sensitively.

### 2.2 `name`

`win_update_name` (`win.c:874-908`):

* `if (!w->client_win) return 0;` (`win.c:878-880`) — no client window ⇒ name untouched.
* Tries `_NET_WM_NAME` first; **falls back to `WM_NAME`** if that fails (`win.c:882-887`).
* If both fail: `free(w->name); w->name = NULL; return -1` (`win.c:888-892`).
* Otherwise only `strlst[0]` is used; returns `1` if the string changed, `0` if identical
  (`win.c:895-900`).

Both fetches go through `wid_get_text_prop`, so a `_NET_WM_NAME` that is not
`STRING`/`UTF8_STRING`/`C_STRING` with format 8 counts as "unset" (`x.c:127-138`) and falls
through to `WM_NAME`.

`name = 'slop'` therefore compares `strcmp(w->name, "slop")`.

### 2.3 NULL fields: match fails, and the negation asymmetry

For a predefined **string** target, `ntargets` is 1 and `targets[0]` may be `NULL`:

```
if (ntargets == 0) goto fail_str;
for (i…) if (!targets[i]) goto fail_str;
*perr = false;
```
(`c2.c:1502-1510`). A `NULL` field jumps to `fail_str` **without clearing `*perr`**, so the
leaf is an *error*, not a `false`. In `c2_match_once` an error on a non-`OEXISTS` leaf gives
`result = false` (`c2.c:1654-1655`) — so a plain `class_g = 'x'` correctly does not match a
window with no `WM_CLASS`. But because negation is applied afterwards (`c2.c:1657-1658`),
`!class_g = 'x'` is `true` in that case. No crash, no log message.

`WINTYPES[w->window_type]` is never `NULL` (§2.4), so `window_type` rules cannot error this way.

### 2.4 `window_type` string table and index computation

Table (`picom.c:75-79`, declared `common.h:381`):

```
const char *const WINTYPES[NUM_WINTYPES] = {
    "unknown",    "desktop", "dock",         "toolbar", "menu",
    "utility",    "splash",  "dialog",       "normal",  "dropdown_menu",
    "popup_menu", "tooltip", "notification", "combo",   "dnd",
};
```

Index enum `wintype_t` (`win_defs.h:4-21`): `WINTYPE_UNKNOWN=0, DESKTOP=1, DOCK=2, TOOLBAR=3,
MENU=4, UTILITY=5, SPLASH=6, DIALOG=7, NORMAL=8, DROPDOWN_MENU=9, POPUP_MENU=10, TOOLTIP=11,
NOTIFICATION=12, COMBO=13, DND=14, NUM_WINTYPES=15`. Index and string are positionally paired.

`w->window_type` is computed by `win_update_wintype` (`win.c:1408-1428`):

1. `wid_get_prop_wintype(ps, w->client_win)` (`win.c:952-968`): reads `_NET_WM_WINDOW_TYPE` on
   the **client window** as `ATOM`/32, up to 32 items, and returns the **first property value
   whose atom matches** `ps->atoms_wintypes[j]`, scanning `j` from 1 to `NUM_WINTYPES-1`
   *inside* the outer loop over property items (`win.c:956-963`). I.e. the property's own order
   wins, not the enum order. No match ⇒ `WINTYPE_UNKNOWN`.
2. EWMH fallback (`win.c:1417-1423`): if `WINTYPE_UNKNOWN`, then `WINTYPE_NORMAL` if the window
   is override-redirect **or** has no `WM_TRANSIENT_FOR`; otherwise `WINTYPE_DIALOG`.
3. If the type changed, `win_on_factor_change(ps, w)` is called directly (`win.c:1425-1427`).

`ps->atoms_wintypes[]` (`common.h:371`) is populated at startup from
`_NET_WM_WINDOW_TYPE_<ENUMNAME>` for indices 1..14, with
`atoms_wintypes[WINTYPE_UNKNOWN] = 0` (`picom.c:1818-1836`). The `== 0` entry can never match a
real property value, so `WINTYPE_UNKNOWN` is unreachable from step 1.

So `window_type = 'dock'` ≡ `w->window_type == WINTYPE_DOCK` and `window_type = 'desktop'` ≡
`== WINTYPE_DESKTOP`, exact case-sensitive `strcmp`.

---

## 3. The `focused` predicate

Integer branch of `c2_match_once_leaf`:

```
case C2_L_PFOCUSED: predef_target = win_is_focused_raw(ps, w); break;
```
(`c2.c:1360-1362`), with `*perr = false` set for all predefined integer targets
(`c2.c:1343`) and `ntargets = 1` (`c2.c:1373-1374`).

```
bool win_is_focused_raw(const session_t *ps, const struct managed_win *w) {
    return w->a.map_state == XCB_MAP_STATE_VIEWABLE && ps->active_win == w;
}
```
(`win.c:2969-2971`).

So:

* **`focused` reads `win_is_focused_raw`, i.e. `ps->active_win == w && mapped`. It does *not*
  read `w->focused`.**
* **`focus-exclude` does NOT affect the `focused` predicate.** `focus-exclude` is matched in
  `win_update_focused` and only ever forces `w->focused = true` (`win.c:141-147`); `w->focused`
  is a separate field (`win.h:225`) consumed by `win_calc_opacity_target` (`win.c:1069`,
  `win.c:1075`), not by c2.

### 3.1 `w->focused` (the *other* focused flag) — full truth table

Not a c2 target, but needed to avoid confusing the two. `win_update_focused`
(`win.c:133-156`):

```
if (UNSET != w->focused_force) { w->focused = w->focused_force; }
else {
    w->focused = win_is_focused_raw(ps, w);
    if (ps->o.wintype_option[w->window_type].focus                                  // (1)
        || (ps->o.mark_wmwin_focused && w->wmwin)                                   // (2)
        || (ps->o.mark_ovredir_focused && w->base.id == w->client_win && !w->wmwin) // (3)
        || (w->a.map_state == XCB_MAP_STATE_VIEWABLE &&
            c2_match(ps, w, ps->o.focus_blacklist, NULL)))                          // (4)
        w->focused = true;
    if (ps->o.track_leader && ps->active_leader &&
        win_get_leader(ps, w) == ps->active_leader)                                 // (5)
        w->focused = true;
}
```

With this config all five paths are live, and `||` short-circuits left to right, so **(4), the
actual `focus-exclude` match, is frequently never evaluated**:

1. `wintype_option[t].focus` defaults to **`true` for every wintype except
   `WINTYPE_UNKNOWN`, `WINTYPE_NORMAL` and `WINTYPE_UTILITY`** (`config.c:397-405` sets those
   three to `false`; `config.c:415-418` sets all remaining ones to `true`). `picom.conf` sets no
   per-wintype overrides, so e.g. a **dock (Polybar) is already unconditionally
   `focused = true` via (1)** and `focus-exclude`'s `class_g = 'Polybar'` rule is dead code for
   it. Only `unknown`/`normal`/`utility` windows reach (2)-(4) at all.
2. `mark-wmwin-focused = true` (`picom.conf:109`) ⇒ any window with `w->wmwin` (a frame with a
   `WM_STATE`-bearing descendant and not override-redirect; set in `win_recheck_client`,
   `win.c:1542`, `win.c:1556`) is forced focused.
3. `mark-ovredir-focused = true` (`picom.conf:110`) ⇒ any window that is its own client and not
   a wmwin is forced focused. `win_recheck_client` sets `client_win = base.id` and
   `wmwin = !override_redirect` when no `WM_STATE` descendant exists (`win.c:1554-1559`), so
   this fires for **override-redirect windows** — the usual shape of a `slop` overlay. So
   `focus-exclude`'s slop rules are also usually pre-empted.
4. The `focus-exclude` match itself, additionally gated on `map_state == VIEWABLE`.
5. `ps->o.track_leader` is derived `true` because `detect-transient`/`detect-client-leader` are
   both on (`options.c:622-625`, `picom.conf:106-107`), so **any window sharing a leader with
   `ps->active_leader` is forced focused** (leader resolution `win_get_leader_raw`,
   `win.c:1909-1931`, cached in `w->cache_leader`, `win.h:221`). `active_leader` is maintained by
   `win_on_focus_change` (`win.c:1975-1999`) and `win_set_leader` (`win.c:1857-1880`).

Practical upshot for a 1:1 rewrite: `focus-exclude` in this config changes nothing observable
that (1)/(3)/(5) do not already produce. Implement it anyway for exactness, but do not rely on
it as the mechanism.
* `ps->active_win` is set only by `win_set_focused` (`win.c:2004-2022`), which itself refuses
  non-viewable windows (`win.c:2006-2008`). With `use-ewmh-active-win = true`
  (`picom.conf:108`) it is driven by `update_ewmh_active_win` → `_NET_ACTIVE_WINDOW` on the root
  window, resolved with `find_win_all` (`picom.c:322-332`), which tries
  `find_managed_win` → `find_toplevel` → `find_managed_window_or_parent` and rejects
  `0`/`PointerRoot`/root/overlay (`picom.c:143-153`); called from `recheck_focus`
  (`picom.c:341-346`), which runs in the critical section whenever `!ps->active_win` or the X
  input focus disagrees with `ps->active_win->base.id` (`picom.c:1420-1427`). A
  `_NET_ACTIVE_WINDOW` PropertyNotify on root only sets `ps->pending_updates = true`
  (`event.c:456-458`).
* Since `active_win` is a single pointer and `find_win_all` may resolve a client window to its
  frame, exactly one managed window has `focused == true` at a time.
* `w->focused_force` (D-Bus) bypasses `win_update_focused` but never affects the c2 predicate
  (`win.c:134-136`).

Note: the comment "Focus needs to be updated first, as other rules might depend on the focused
state" at `win.c:1358-1359` is vestigial with respect to the c2 predicate (which reads
`active_win` directly); the ordering only matters because `win_update_opacity_target` →
`win_calc_opacity_target` reads `w->focused`.

`focused` is an exists-operator leaf (no `=` in our rules), so per `c2.c:1408-1410` the result
is `tgt != 0` — exactly `win_is_focused_raw`.

---

## 4. Which window a property target is evaluated on

```
const xcb_window_t wid = (pleaf->tgt_onframe ? w->client_win : w->base.id);
```
(`c2.c:1323`).

> **Naming trap:** `tgt_onframe` is set by `@` (`c2.c:603-607`) and selects the **client
> window**. Without `@` the property is read from `w->base.id`, the top-level/frame window.
> `man/picom.1.asciidoc:300` states the intent: "'CLIENT/FRAME' is a single `@` if the window
> attribute should be looked up on client window, nothing if on frame window".

So both `_NET_WM_STATE@:32a …` and `_GTK_FRAME_EXTENTS@:c` are evaluated on **`w->client_win`**.
There are no `C2_L_TCLIENT`/`C2_L_TFRAME` flags in this fork.

Guard: `if (pleaf->predef == C2_L_PUNDEFINED && !wid) return;` (`c2.c:1326-1328`) — with
`*perr` still `true`, so the leaf errors (⇒ `false`, or `true` if negated). `w->client_win` is
`XCB_NONE` until the first `win_recheck_client` (`win.c:1701` initializer; set at
`win.c:1437-1438`), and `win_recheck_client` sets it to `w->base.id` when no descendant with
`WM_STATE` is found (`win.c:1554-1559`). Since `WIN_FLAGS_CLIENT_STALE` is only processed for
windows that are `win_is_real_visible` (`win.c:648-658`), an unmapped never-mapped window has
`client_win == 0` and *all* property-target rules error out on it.

---

## 5. Caching and invalidation

### 5.1 There is no per-condition cache

`c2_lptr_t` (`c2.c:166-170`) holds only `{ptr, data, next}` — no cached result. The doc comment
on `c2_match` still mentions a `cache` parameter (`c2.c:1667`) but the signature has none
(`c2.c:1670-1671`, `c2.h:26-27`). Every `c2_match` call re-walks the tree and re-issues X
property requests. What *is* cached is the **outcome**, in `struct managed_win` fields.

### 5.2 Where each list is evaluated and what it writes

| List | Evaluated in | Cached in | Guarded by `map_state == VIEWABLE`? |
|---|---|---|---|
| `focus-exclude` | `win_update_focused` (`win.c:141-147`) | `w->focused` (`win.h:225`) | yes, inline: `w->a.map_state == XCB_MAP_STATE_VIEWABLE && c2_match(...)` (`win.c:144-145`) |
| `animation-exclude` | `win_should_animate` (`win.c:1100-1113`) | **not cached** | no |
| `shadow-exclude` | `win_determine_shadow` (`win.c:1214`) | `w->shadow` (`win.h:273`) | yes (`win.c:1209`) |
| `blur-background-exclude` | `win_determine_blur_background` (`win.c:1298`) | `w->blur_background` | yes, early return (`win.c:1289-1291`) |
| `rounded-corners-exclude` | `win_determine_rounded_corners` (`win.c:1319`) | `w->corner_radius` (`win.h:258`) | **no** |
| `opacity-rule` | `win_update_opacity_rule` (`win.c:1342`) | `w->opacity_is_set`, `w->opacity_set` (`win.h:253-255`) | yes, early return (`win.c:1335-1337`) |
| `unredir-if-possible-exclude` | `win_on_factor_change` (`win.c:1370-1373`) | `w->unredir_if_possible_excluded` (`win.h:187`) | yes (`win.c:1370`) |
| `fade-exclude` | `win_on_factor_change` (`win.c:1375`) | `w->fade_excluded` (`win.h:265`) | **no** |

Initial values in `fill_win`'s `win_def` (`win.c:1647-1731`): `fade_excluded = false`
(`win.c:1717`), `unredir_if_possible_excluded = false` (`win.c:1718`), `opacity_is_set = false`
/ `opacity_set = 1` (`win.c:1711-1712`), `corner_radius = 0` (`win.c:1730`), `shadow = false`
(`win.c:1697`), `blur_background = false` (`win.c:1653`), `focused = false` (`win.c:1706`),
`name`/`class_instance`/`class_general`/`role` all `NULL` (`win.c:1721-1724`).

Consumers of the cached values: `win_should_fade` (`win.c:1085-1095`) reads `fade_excluded`;
`win_calc_opacity_target` reads `opacity_is_set`/`opacity_set` (`win.c:1060-1061`);
`picom.c:920,928` read `unredir_if_possible_excluded`.

### 5.3 `win_on_factor_change` — the central re-evaluation point (`win.c:1356-1380`)

In order:

1. `win_update_focused(ps, w)` (`win.c:1360`) → re-matches `focus-exclude`.
2. `win_determine_shadow(ps, w)` **only if**
   `w->animation_progress > 0.99999999 || (w->animation_progress == 0.0 && ps->animation_time != 0L)`
   (`win.c:1362-1364`) — fork-specific gate; shadow rules are otherwise not re-evaluated
   mid-animation.
3. `win_determine_blur_background` (`win.c:1365`).
4. `win_determine_rounded_corners` (`win.c:1366`).
5. `w->mode = win_calc_mode(w)` (`win.c:1367`).
6. `win_update_opacity_rule` (`win.c:1369`).
7. `unredir_if_possible_excluded` if viewable (`win.c:1370-1373`).
8. `fade_excluded` unconditionally (`win.c:1375`).
9. `win_update_opacity_target` (`win.c:1377`) — may start a fade.
10. `w->reg_ignore_valid = false` (`win.c:1379`).

**Asymmetry to reproduce:** for an unmapped/unviewable window, `opacity_is_set`/`opacity_set`,
`blur_background` and `unredir_if_possible_excluded` keep their **previous (stale)** values,
while `fade_excluded` and `corner_radius` are updated live. `win_determine_rounded_corners`
also calls `win_is_fullscreen` (`win.c:1318`), a live `_NET_WM_STATE` fetch on the client window
(`win.c:2942-2944` → `win.c:2829-2850`, reads up to 12 words and looks for
`_NET_WM_STATE_FULLSCREEN`), so rounded corners depend on a property that is *not* on the
stale-property path.

### 5.4 Callers of `win_on_factor_change`

* `win_process_update_flags` when `WIN_FLAGS_FACTOR_CHANGED` is set — always **last**, after
  client/size/position/property processing (`win.c:769-774`).
* `win_update_wintype` when the type changed (`win.c:1425-1427`).
* `win_mark_client` (`win.c:1471`) — i.e. on every `win_recheck_client` (`win.c:1567`).
* `win_set_focused_force` (D-Bus) (`win.c:1255`).
* `win_set_leader` when the leader changed (`win.c:1879`) and `group_on_factor_change` for every
  window in the group (`win.c:163-176`, called at `win.c:1874-1875`, `win.c:1986-1993`).
* `win_on_focus_change` (`win.c:1998`), called from `win_set_focused` for both the old and the
  new active window (`win.c:2018-2021`).
* `win_update_bounding_shape` (`win.c:2117`) — so every ShapeNotify re-evaluates everything.

### 5.5 `WIN_FLAGS_FACTOR_CHANGED` sources

Flags enum at `win_defs.h:70-97`; set/clear helpers `win.c:2853-2882`.

* `fill_win`: a new window starts with
  `CLIENT_STALE | SIZE_STALE | POSITION_STALE | PROPERTY_STALE | FACTOR_CHANGED`
  (`win.c:1839-1841`), plus an explicit initial stale-property set of
  `{_NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_OPACITY, _NET_FRAME_EXTENTS, WM_NAME, _NET_WM_NAME,
  WM_CLASS, WM_WINDOW_ROLE, _COMPTON_SHADOW, WM_CLIENT_LEADER, WM_TRANSIENT_FOR}`
  (`win.c:1842-1849`).
* ConfigureNotify with a position or size change: `win_set_flags(mw, WIN_FLAGS_FACTOR_CHANGED)`
  plus `POSITION_STALE`/`SIZE_STALE` and `ps->pending_updates = true`
  (`event.c:211-242`, dispatch at `event.c:249-257`).
* ShapeNotify: `SIZE_STALE` (`event.c:648-655`) → `win_update_bounding_shape` →
  `win_on_factor_change` (`win.c:751`, `win.c:2117`).
* `win_update_properties` sets `FACTOR_CHANGED` only when a name/class/role update reports a
  change (see §5.6).
* Tracked-atom PropertyNotify (see §5.7).
* `destroy_win_start` **clears** `SIZE_STALE | POSITION_STALE | PROPERTY_STALE |
  FACTOR_CHANGED | CLIENT_STALE` before entering `WSTATE_DESTROYING` (`win.c:2456-2460`), and
  `win_set_flags`/`win_clear_flags` become no-ops on a destroying window unless
  `animation_progress == 1.0` (`win.c:2855-2862`, `win.c:2871-2879`). `unmap_win_start`
  (`win.c:2477-2546`) does **not** clear factor flags; it only clears a pending
  `WIN_FLAGS_MAPPED` when already unmapping (`win.c:2493-2505`).

The flags are drained once per frame in `refresh_windows` → `win_process_update_flags`
(`picom.c:1371-1375`, called from `handle_pending_updates`, `picom.c:1418`), inside the server
grab (`picom.c:1396-1439`) — which is what satisfies the `assert(ps->server_grabbed)` in
`c2_match` (`c2.c:1672`).

### 5.6 `win_update_properties` (`win.c:429-475`) — the stale-property path

| Stale atom | Action |
|---|---|
| `_NET_WM_WINDOW_TYPE` | `win_update_wintype` (`win.c:430-432`) → `win_on_factor_change` only if the type changed |
| `_NET_WM_WINDOW_OPACITY` | `win_update_opacity_prop` + `win_update_opacity_target` (`win.c:434-439`) — **no** factor change |
| `_NET_FRAME_EXTENTS` | `win_update_frame_extents` + damage (`win.c:441-444`) |
| `WM_NAME` or `_NET_WM_NAME` | `win_update_name`; `FACTOR_CHANGED` **only if it returns 1** (`win.c:446-451`) |
| `WM_CLASS` | `win_update_class`; `FACTOR_CHANGED` **only if it returns true** (`win.c:453-457`) |
| `WM_WINDOW_ROLE` | `win_update_role`; `FACTOR_CHANGED` only if it returns 1 (`win.c:459-463`) |
| `_COMPTON_SHADOW` | `win_update_prop_shadow` (`win.c:465-467`) |
| `WM_CLIENT_LEADER` or `WM_TRANSIENT_FOR` | `win_update_leader` (`win.c:469-472`) |

Then `win_clear_all_properties_stale(w)` (`win.c:474`), which also clears
`WIN_FLAGS_PROPERTY_STALE` (`win.c:2914-2917`).

> **Bug to preserve (or knowingly deviate from):** a name that goes *set → unset* returns `-1`
> (`win.c:891`) and a `WM_CLASS` fetch failure returns `false` (`win.c:1953`) — **neither sets
> `FACTOR_CHANGED`**, even though `win_update_class` has already freed and NULLed both class
> fields (`win.c:1946-1949`). So after e.g. `WM_CLASS` is deleted, `w->class_general` becomes
> `NULL` but `fade_excluded`/`opacity_set`/… keep their old values until some other event
> triggers a factor change.

Stale-property bookkeeping is a bitmap indexed by atom value: `win_set_properties_stale`
(`win.c:2884-2912`, growing `w->stale_props`), `win_fetch_and_unset_property_stale`
(`win.c:2919-2929`), wrapper `win_set_property_stale` (`win.h:481`).

### 5.7 `ev_property_notify` (`event.c:438-578`) — routing and tracked atoms

Root window (`event.c:454-468`): only `_NET_ACTIVE_WINDOW` (⇒ `pending_updates = true`, focus is
rechecked later) and root-background atoms (⇒ `root_damaged`) are handled; everything else on
root returns early.

Non-root: `ps->pending_updates = true` unconditionally (`event.c:470`), then:

* `WM_STATE` (`event.c:472-488`): if `find_toplevel(ev->window)` is NULL, reset the event mask
  and mark `find_managed_window_or_parent(ev->window)`'s toplevel `CLIENT_STALE`. Returns.
* `_NET_WM_WINDOW_TYPE` → `find_toplevel` → `win_set_property_stale` (`event.c:492-497`).
* `_NET_WM_BYPASS_COMPOSITOR` → `queue_redraw` (`event.c:499-502`).
* `_NET_WM_WINDOW_OPACITY` → `find_managed_win(ev->window) ?: find_toplevel(ev->window)`
  (`event.c:505-510`).
* `_NET_FRAME_EXTENTS`, `WM_NAME`/`_NET_WM_NAME`, `WM_CLASS`, `WM_WINDOW_ROLE` → `find_toplevel`
  (i.e. **client-window-only** lookup) (`event.c:513-542`).
* `_COMPTON_SHADOW` → `find_managed_win` (**frame-only**) (`event.c:545-550`).
* `WM_TRANSIENT_FOR` (if `detect-transient`) / `WM_CLIENT_LEADER` (if `detect-client-leader`) →
  `find_toplevel` (`event.c:553-559`).
* **Tracked atoms** (`event.c:561-577`):

```
for (latom_t *platom = ps->track_atom_lst; platom; platom = platom->next) {
    if (platom->atom == ev->atom) {
        auto w = find_managed_win(ps, ev->window);
        if (!w) w = find_toplevel(ps, ev->window);
        if (w) win_set_flags(w, WIN_FLAGS_FACTOR_CHANGED);
        break;
    }
}
```

So a tracked-atom change on **either** the frame (`find_managed_win`, matching `w->base.id`,
`win.c:2751-2760`) **or** the client window (`find_toplevel`, matching `w->client_win`,
`win.c:2768-2786`) sets `FACTOR_CHANGED` on the managed window — frame lookup first. No
stale-property bit is set (the comment at `event.c:570-572` explains: the rule engine re-reads
the property itself).

**Which atoms are tracked.** `c2_l_postprocess` (`c2.c:1013-1095`): for a leaf with
`predef == C2_L_PUNDEFINED` it interns the target name with `get_atom(ps->atoms, pleaf->tgt)`
(`c2.c:1020-1026`) — `xcb_intern_atom` with `only_if_exists = 0` (`atom.c:9-24`), so this never
fails for a well-formed name — and then appends the atom to `ps->track_atom_lst` if not already
present (`c2.c:1029-1043`). **Predefined targets keep `tgtatom == 0` and are never tracked.**
Post-processing also warns about lowercase characters in a property target name
(`c2.c:1046-1054`) and compiles PCRE patterns (`c2.c:1057-1092`).

`c2_list_postprocess` is called once at startup for exactly these lists
(`picom.c:1839-1846`): `unredir_if_possible_blacklist`, `shadow_blacklist`, `fade_blacklist`,
`blur_background_blacklist`, `opacity_rules`, `rounded_corners_blacklist`, `focus_blacklist`,
`animation_blacklist`. Any failure is fatal there.

> For this `picom.conf`, `ps->track_atom_lst` is exactly
> **`{_NET_WM_STATE, _GTK_FRAME_EXTENTS}`** — `_NET_WM_STATE` from the (functionally inert)
> `shadow-exclude` rule and `_GTK_FRAME_EXTENTS` from `blur-background-exclude`. List order is
> the reverse of post-processing order, but it is only searched linearly, so order is
> unobservable. Freed at `picom.c:2136-2141`.
>
> Therefore: a `_NET_WM_STATE` change (maximize, fullscreen, hidden, focused, …) or a
> `_GTK_FRAME_EXTENTS` change on any window re-runs **all** of `win_on_factor_change` for that
> window — focus, blur, rounded corners, mode, opacity rules, unredir exclusion, fade
> exclusion, opacity target. This is the main dynamic re-evaluation trigger in this config
> besides configure/shape/name/class changes.

PropertyNotify is only delivered for windows we selected it on: `determine_evmask`
(`picom.c:294-314`) adds `XCB_EVENT_MASK_PROPERTY_CHANGE` for frames (`WIN_EVMODE_FRAME`, set
unconditionally in `fill_win`, `win.c:1819-1821`) and for client windows (`WIN_EVMODE_CLIENT`,
set in `win_mark_client`, `win.c:1446-1453`). With `use-ewmh-active-win = true`,
`XCB_EVENT_MASK_FOCUS_CHANGE` is **not** selected (`picom.c:302-304`).

---

## 6. `opacity-rule` parsing, storage and precedence

### 6.1 Parsing the `NN:` prefix — `parse_rule_opacity` (`config.c:280-305`)

```
long val = strtol(src, &endptr, 0);           // base 0 → "0x5a" and octal "070" are accepted
if (!endptr || endptr == src) error("No opacity specified");
if (val > 100 || val < 0)     error("Opacity %ld invalid");
while (*endptr && isspace(*endptr)) ++endptr; // spaces allowed before ':'
if (':' != *endptr) error("Opacity terminator not found");
++endptr;
return c2_parse(res, endptr, (void *)val);
```

Notes: the value range is **0..100 inclusive**; base 0 means a leading `0` is octal; whitespace
is allowed between the number and `:`; the condition string handed to `c2_parse` is everything
after the `:` (leading spaces are skipped by `c2_parse_grp`). The percentage is stored as the
condition's `void *data` — an integer smuggled in a pointer (`config.c:303-304`).

Called from `parse_cfg_condlst_opct` (`config_libconfig.c:141-161`) for the `opacity-rule`
array (`config_libconfig.c:396-397`), iterating the array **backwards** (§1.2) so the list ends
up in config order.

### 6.2 Applying it — `win_update_opacity_rule` (`win.c:1334-1349`)

```
if (w->a.map_state != XCB_MAP_STATE_VIEWABLE) return;    // 1335-1337
double opacity = 1.0; bool is_set = false; void *val = NULL;
if (c2_match(ps, w, ps->o.opacity_rules, &val)) {
    opacity = ((double)(long)val) / 100.0;               // 1343
    is_set = true;
}
w->opacity_set = opacity;                                // 1347
w->opacity_is_set = is_set;                              // 1348
```

* Percent → fraction: `90 → 0.9`, `80 → 0.8` (`win.c:1343`).
* `c2_match` returns on the **first matching rule in list order = first in config order**
  (`c2.c:1674-1682`), writing that rule's `data` into `*pdata` (`c2.c:1676-1677`).
  **First match wins**; later matching rules are never consulted.
* No match ⇒ `opacity_set = 1.0`, `opacity_is_set = false` (the reset is unconditional at
  `win.c:1347-1348`, so a rule that stops matching is cleared correctly — as long as the window
  is viewable; see the early return).
* Called only from `win_on_factor_change` (`win.c:1369`).

For this config the two `code` rules are mutually exclusive (`focused` vs `!focused`), so
ordering does not change behavior here — but the order rule above must still be implemented.

### 6.3 Interaction with other opacity sources — `win_calc_opacity_target` (`win.c:1043-1080`)

Documented priority (`win.c:1032-1036`) and the code:

1. `WSTATE_UNMAPPED` / `UNMAPPING` / `DESTROYING` ⇒ 0 (`win.c:1046-1052`); fork addition:
   `WSTATE_FADING && (animation_is_tag & ANIM_FADE)` ⇒ 0 (`win.c:1053-1055`).
2. `w->has_opacity_prop` ⇒ `opacity_prop / OPAQUE` (`win.c:1058-1059`). With
   `detect-client-opacity = true` (`picom.conf:105`), `win_update_opacity_prop`
   (`win.c:2123-2140`) reads `_NET_WM_WINDOW_OPACITY` from the frame first and falls back to the
   client window unless `w->base.id == w->client_win`.
3. **else** `w->opacity_is_set` ⇒ `w->opacity_set` (`win.c:1060-1061`) ← the opacity rule.
4. **else** per-wintype opacity if not NaN (`win.c:1062-1063`) — unset in this config, so NaN.
5. **else** `win_is_focused_raw(ps, w)` ⇒ `active_opacity` (0.99); else if `!w->focused` ⇒
   `inactive_opacity` (0.9) (`win.c:1065-1072`). Note: a window whose `w->focused` was forced
   true by any of the five paths in §3.1 — wintype default, `mark-wmwin-focused`,
   `mark-ovredir-focused`, `focus-exclude`, leader grouping — while **not** being
   `ps->active_win` gets **neither** branch and keeps `opacity = 1` (initialized at
   `win.c:1044`), because the `active` branch needs `win_is_focused_raw` and the `inactive`
   branch needs `!w->focused`. Since docks/menus/dialogs/etc. default to `focus = true`
   (`config.c:415-418`), most non-`normal` windows are simply opaque here.
6. `inactive_opacity_override` override (`win.c:1074-1077`) — disabled here
   (`picom.conf:44`), so it never fires.

So a VS Code window (`class_g == "code"`) that does not set `_NET_WM_WINDOW_OPACITY` gets
0.9 when it is `ps->active_win`, 0.8 otherwise; if it *does* set the opacity property, the
property wins and the rules are ignored.

The target is committed by `win_update_opacity_target` (`win.c:2683-2732`), which drives the
`WSTATE_MAPPED → WSTATE_FADING` transition and the `opacity_target_old` bookkeeping; it is
called at the end of `win_on_factor_change` (`win.c:1377`) and from `map_win_start`
(`win.c:2660`) / `unmap_win_start` (`win.c:2513`).

---

## 7. `animation-exclude`

There is **no cache field** for it (no `w->animation_is_excluded` in this fork). It is matched
live, every time, in `win_should_animate` (`win.c:1100-1113`):

```
bool win_should_animate(session_t *ps, const struct managed_win *w) {
    if (!ps->o.animations) return false;                                   // 1101-1103
    if (ps->o.wintype_option[w->window_type].animation == 0) return false; // 1104-1107
    if (c2_match(ps, w, ps->o.animation_blacklist, NULL)) return false;    // 1108-1111
    return true;
}
```

Call sites:

* `win_process_update_flags` (`win.c:678`), inside the
  `SIZE_STALE | POSITION_STALE` branch: if it returns true, the animation is (re)initialized
  (`init_animation`, `win.c:687`, destination/geometry setup `win.c:688-744`); if false, the
  geometry is applied instantly: `w->g = w->pending_g;` (`win.c:745-747`). This is the single
  place where exclusion is observable for open/move/resize.
* The per-frame animation *step* in `paint_preprocess` (`picom.c:616-619`) does **not** call
  `win_should_animate`; it is gated on
  `ps->o.animations && !isnan(progress) && progress <= 0.999999999 &&
  ps->o.wintype_option[w->window_type].animation != 0 && win_is_mapped_in_x(w)` — only the
  wintype half of the test, with no `c2_match`. Exclusion therefore works purely by never
  initializing an animation (`w->animation_progress` stays 1.0 from `fill_win`, `win.c:1664`, and
  `w->g = w->pending_g` is applied instantly at `win.c:746`).

Because `c2_match` asserts `ps->server_grabbed` (`c2.c:1672`), `win_should_animate` may only be
called from the critical section — which `win_process_update_flags` is (`picom.c:1418`).

**Unmap is not gated by `animation-exclude`.** `unmap_win_start` runs its unmap animation under
a different test (`win.c:2515`):

```
if (ps->o.animations && ps->o.animation_for_unmap_window != OPEN_WINDOW_ANIMATION_NONE &&
    ps->o.wintype_option[w->window_type].animation) { … init_animation(ps, w); … }
```

i.e. no `c2_match` — so a window matching `animation-exclude` (`class_g = 'Polybar'` or
`'slop'`) still gets an unmap/close animation. Reproduce this asymmetry, or record it as a
deliberate deviation.

`init_animation` has **exactly two callers** in the tree: `win.c:687`
(`win_process_update_flags`, exclusion-gated) and `win.c:2517` (`unmap_win_start`, not
exclusion-gated). `destroy_win_start` (`win.c:2415-2475`) starts no animation at all — a
destroyed window only fades out via `WSTATE_DESTROYING` (`win.c:2463`), so `animation-exclude`
is irrelevant on destroy.

`animation-exclude` is post-processed like the other lists (`picom.c:1846`), but since both of
its rules use the predefined `class_g` target, it contributes nothing to
`ps->track_atom_lst`; re-evaluation happens implicitly because the match is not cached.

---

## Appendix — concrete parse results for the required rules

| Rule | Parsed leaf/tree |
|---|---|
| `class_g = 'slop'` | leaf: `predef=PCLASSG`, `type=TSTRING`, `op=OEQ`, `match=MEXACT`, `ignorecase=false`, `ptnstr="slop"`; ⇒ `strcmp(w->class_general, "slop") == 0` |
| `class_g = 'Polybar'` | as above, `"Polybar"` (case-sensitive) |
| `class_g = 'rofi'` | as above, `"rofi"` |
| `class_g = 'code'` | as above, `"code"` |
| `name = 'slop'` | leaf: `predef=PNAME`; ⇒ `strcmp(w->name, "slop") == 0`; `w->name` = `_NET_WM_NAME`[0] else `WM_NAME`[0] |
| `window_type = 'dock'` | leaf: `predef=PWINDOWTYPE`; ⇒ `strcmp(WINTYPES[w->window_type], "dock") == 0` ⇔ `window_type == WINTYPE_DOCK` (2) |
| `window_type = 'desktop'` | ⇔ `window_type == WINTYPE_DESKTOP` (1) |
| `class_g = 'code' && focused` | `AND(leaf(class_g==\"code\"), leaf(predef=PFOCUSED, op=OEXISTS))` ⇒ `class_general=="code" && win_is_focused_raw(w)` |
| `class_g = 'code' && !focused` | same with `neg=true` on the `focused` leaf ⇒ `… && !win_is_focused_raw(w)` |
| `_NET_WM_STATE@:32a *= '_NET_WM_STATE_HIDDEN'` | leaf: `tgt="_NET_WM_STATE"`, `tgt_onframe=true` (client win), `index=0`, `format=32`, `type=TATOM`, `op=OEQ`, `match=MCONTAINS`; ⇒ `strstr(atom_name(_NET_WM_STATE[0]), "_NET_WM_STATE_HIDDEN") != NULL`; **first element only** |
| `_GTK_FRAME_EXTENTS@:c` | leaf: `tgt="_GTK_FRAME_EXTENTS"`, `tgt_onframe=true`, `index=0`, `format=0`, `type=TCARDINAL`, `op=OEXISTS`, `ptntype=PTINT` (set in post-process); ⇒ true iff the property exists on the client window with type `CARDINAL` (any format, value ignored) |
| `90:class_g = 'code' && focused` | opacity 90 → `data=(void*)90`; on match `opacity_set = 0.9`, `opacity_is_set = true` |
