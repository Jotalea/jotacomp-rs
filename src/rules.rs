// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Derived in part from picom (https://github.com/yshui/picom) and the animation fork this
// repository is based on: src/c2.c (MIT), src/config.c (MIT).
// Upstream copyright holders and the full derivation table are in NOTICE.

//! The subset of picom's `c2` condition language that `picom.conf` uses, built by hand
//! (no parser). Semantics verified in `notes/notes_rules.md`:
//! - `class_g = 'X'`: `WM_CLASS[1]` of the client, exact, case-sensitive (`c2.c:1521-1525`);
//!   a missing field is a leaf *error* → false, and `!` is applied after the error clamp
//!   (`c2.c:1654-1658`), so `!class_g = 'x'` is true for a window without WM_CLASS.
//! - `name = 'X'`: `_NET_WM_NAME[0]` falling back to `WM_NAME[0]` of the client.
//! - `window_type = 'X'`: `WINTYPES[w.window_type]`.
//! - `focused`: `win_is_focused_raw` (`c2.c:1360-1362`), NOT the rule-adjusted `w.focused`.
//! - `_GTK_FRAME_EXTENTS@:c`: property exists on the client (`@`) with type CARDINAL
//!   (`c2.c:1303`, `x.c:55`); missing → false.
//! - `A && B`: short-circuit, each side clamped first (`c2.c:1608-1611`).
//! - A list matches on the first condition that matches, in config order (`c2.c:1674-1682`).

use crate::x::atoms::WinType;
use x11rb::protocol::xproto::Atom;

#[derive(Clone, Debug)]
pub enum Cond {
    ClassG(&'static str),
    Name(&'static str),
    WindowType(WinType),
    Focused,
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    /// `<atom>@:c` — client property exists with type CARDINAL
    ClientPropExistsCardinal(fn(&crate::x::Atoms) -> Atom),
}

/// What the evaluator needs from a window. Filled by the caller (inside the server grab,
/// like `c2_match`, `c2.c:1672`).
pub struct MatchCtx<'a> {
    pub class_general: Option<&'a str>,
    pub name: Option<&'a str>,
    pub window_type: WinType,
    pub raw_focused: bool,
    /// `client_win != XCB_NONE` → the property fetch target; None → property leaves error out
    pub prop_exists_cardinal: &'a dyn Fn(Atom) -> Option<bool>,
    pub atoms: &'a crate::x::Atoms,
}

impl Cond {
    /// `c2_match_once`: returns the clamped, negated boolean.
    pub fn eval(&self, c: &MatchCtx) -> bool {
        match self {
            Cond::Not(inner) => !inner.eval(c),
            Cond::And(a, b) => a.eval(c) && b.eval(c),
            Cond::ClassG(s) => c.class_general.map(|v| v == *s).unwrap_or(false),
            Cond::Name(s) => c.name.map(|v| v == *s).unwrap_or(false),
            Cond::WindowType(t) => c.window_type == *t,
            Cond::Focused => c.raw_focused,
            Cond::ClientPropExistsCardinal(f) => {
                let atom = f(c.atoms);
                (c.prop_exists_cardinal)(atom).unwrap_or(false)
            }
        }
    }
}

pub fn list_match(list: &[Cond], c: &MatchCtx) -> bool {
    list.iter().any(|r| r.eval(c))
}

/// `opacity-rule`: first match wins; value is the integer percentage (`win.c:1343`).
pub fn opacity_rule_match(list: &[(u32, Cond)], c: &MatchCtx) -> Option<u32> {
    list.iter().find(|(_, r)| r.eval(c)).map(|(v, _)| *v)
}

fn class_g(s: &'static str) -> Cond {
    Cond::ClassG(s)
}
fn name(s: &'static str) -> Cond {
    Cond::Name(s)
}
fn and(a: Cond, b: Cond) -> Cond {
    Cond::And(Box::new(a), Box::new(b))
}
fn not(a: Cond) -> Cond {
    Cond::Not(Box::new(a))
}

/// The rule lists from `picom.conf`, in file order.
pub struct Rules {
    pub fade_exclude: Vec<Cond>,
    pub animation_exclude: Vec<Cond>,
    pub opacity_rules: Vec<(u32, Cond)>,
    pub focus_exclude: Vec<Cond>,
    pub rounded_corners_exclude: Vec<Cond>,
    pub blur_background_exclude: Vec<Cond>,
    pub unredir_if_possible_exclude: Vec<Cond>,
}

impl Rules {
    pub fn from_config() -> Rules {
        Rules {
            fade_exclude: vec![class_g("slop"), name("slop")],
            animation_exclude: vec![class_g("Polybar"), class_g("slop")],
            opacity_rules: vec![
                (90, and(class_g("code"), Cond::Focused)),
                (80, and(class_g("code"), not(Cond::Focused))),
            ],
            focus_exclude: vec![class_g("Polybar"), class_g("slop"), name("slop")],
            rounded_corners_exclude: vec![
                class_g("Polybar"),
                class_g("rofi"),
                Cond::WindowType(WinType::Dock),
                Cond::WindowType(WinType::Desktop),
            ],
            blur_background_exclude: vec![
                class_g("slop"),
                Cond::ClientPropExistsCardinal(|a| a._GTK_FRAME_EXTENTS),
            ],
            unredir_if_possible_exclude: vec![class_g("slop"), name("slop")],
        }
    }

    /// `ps->track_atom_lst` for this config (`c2.c:1019-1043`): the non-predefined property
    /// targets of every parsed list, including `shadow-exclude`'s `_NET_WM_STATE` even though
    /// shadows are off. A PropertyNotify for these sets `WIN_FLAGS_FACTOR_CHANGED`.
    pub fn tracked_atoms(atoms: &crate::x::Atoms) -> [Atom; 2] {
        [atoms._NET_WM_STATE, atoms._GTK_FRAME_EXTENTS]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(
        class: Option<&'a str>,
        name: Option<&'a str>,
        wt: WinType,
        focused: bool,
        atoms: &'a crate::x::Atoms,
        f: &'a dyn Fn(Atom) -> Option<bool>,
    ) -> MatchCtx<'a> {
        MatchCtx { class_general: class, name, window_type: wt, raw_focused: focused, prop_exists_cardinal: f, atoms }
    }

    fn fake_atoms() -> crate::x::Atoms {
        // SAFETY-free: all-zero atoms struct; only _GTK_FRAME_EXTENTS is read in these tests.
        let mut a: crate::x::Atoms = unsafe { std::mem::zeroed() };
        a._GTK_FRAME_EXTENTS = 77;
        a._NET_WM_STATE = 78;
        a
    }

    #[test]
    fn opacity_rules_first_match_and_focus_semantics() {
        let atoms = fake_atoms();
        let none = |_: Atom| None;
        let r = Rules::from_config();
        let c = ctx(Some("code"), Some("x"), WinType::Normal, true, &atoms, &none);
        assert_eq!(opacity_rule_match(&r.opacity_rules, &c), Some(90));
        let c = ctx(Some("code"), Some("x"), WinType::Normal, false, &atoms, &none);
        assert_eq!(opacity_rule_match(&r.opacity_rules, &c), Some(80));
        let c = ctx(Some("kitty"), Some("x"), WinType::Normal, true, &atoms, &none);
        assert_eq!(opacity_rule_match(&r.opacity_rules, &c), None);
        // missing WM_CLASS: `class_g = 'code'` errors → false; `&&` short-circuits
        let c = ctx(None, None, WinType::Normal, false, &atoms, &none);
        assert_eq!(opacity_rule_match(&r.opacity_rules, &c), None);
    }

    #[test]
    fn negation_after_error_clamp() {
        let atoms = fake_atoms();
        let none = |_: Atom| None;
        let c = ctx(None, None, WinType::Normal, false, &atoms, &none);
        assert!(not(class_g("x")).eval(&c), "!class_g on a window without WM_CLASS is true");
        assert!(!class_g("x").eval(&c));
    }

    #[test]
    fn excludes() {
        let atoms = fake_atoms();
        let none = |_: Atom| None;
        let r = Rules::from_config();
        let slop_by_name = ctx(Some("Other"), Some("slop"), WinType::Normal, false, &atoms, &none);
        assert!(list_match(&r.fade_exclude, &slop_by_name));
        assert!(list_match(&r.focus_exclude, &slop_by_name));
        assert!(list_match(&r.unredir_if_possible_exclude, &slop_by_name));
        assert!(!list_match(&r.animation_exclude, &slop_by_name), "animation-exclude has no name rule");
        let polybar = ctx(Some("Polybar"), Some("polybar-x"), WinType::Dock, false, &atoms, &none);
        assert!(list_match(&r.animation_exclude, &polybar));
        assert!(list_match(&r.rounded_corners_exclude, &polybar));
        let dock_other = ctx(Some("Foo"), None, WinType::Dock, false, &atoms, &none);
        assert!(list_match(&r.rounded_corners_exclude, &dock_other));
        let rofi = ctx(Some("rofi"), Some("rofi"), WinType::Normal, true, &atoms, &none);
        assert!(list_match(&r.rounded_corners_exclude, &rofi));
        assert!(!list_match(&r.blur_background_exclude, &rofi));
    }

    #[test]
    fn gtk_frame_extents_exists_cardinal() {
        let atoms = fake_atoms();
        let r = Rules::from_config();
        let yes = |a: Atom| Some(a == 77);
        let c = ctx(Some("Gtk"), None, WinType::Normal, false, &atoms, &yes);
        assert!(list_match(&r.blur_background_exclude, &c));
        let no_client = |_: Atom| None;
        let c = ctx(Some("Gtk"), None, WinType::Normal, false, &atoms, &no_client);
        assert!(!list_match(&r.blur_background_exclude, &c));
        let wrong_type = |_: Atom| Some(false);
        let c = ctx(Some("Gtk"), None, WinType::Normal, false, &atoms, &wrong_type);
        assert!(!list_match(&r.blur_background_exclude, &c));
    }
}
