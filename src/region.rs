// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Jotalea
//
// Original work. See NOTICE for the license status of original files.

#![allow(dead_code)]
//! Rectangle sets, the equivalent of pixman regions in the C code.
//!
//! A `Region` is a list of non-overlapping rectangles stored in y-x banded order
//! (like pixman: sorted by y1, then x1; rectangles in the same band share y1/y2 and do
//! not touch horizontally). Set semantics are what matters: two regions covering the
//! same pixels are `==` regardless of how they were built.

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x1: x, y1: y, x2: x + w, y2: y + h }
    }
    pub fn empty(&self) -> bool {
        self.x1 >= self.x2 || self.y1 >= self.y2
    }
    pub fn width(&self) -> i32 {
        self.x2 - self.x1
    }
    pub fn height(&self) -> i32 {
        self.y2 - self.y1
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect {
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
            x2: self.x2.min(o.x2),
            y2: self.y2.min(o.y2),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Region {
    rects: Vec<Rect>,
}

impl fmt::Debug for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Region[")?;
        for r in &self.rects {
            write!(f, " {}x{}+{}+{}", r.width(), r.height(), r.x1, r.y1)?;
        }
        write!(f, " ]")
    }
}

impl Region {
    pub const fn new() -> Region {
        Region { rects: Vec::new() }
    }
    pub fn from_rect(r: Rect) -> Region {
        let mut reg = Region::new();
        if !r.empty() {
            reg.rects.push(r);
        }
        reg
    }
    pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Region {
        Region::from_rect(Rect::new(x, y, w, h))
    }
    /// Build from arbitrary (possibly overlapping) rectangles.
    pub fn from_rects(rects: &[Rect]) -> Region {
        let mut reg = Region::new();
        for r in rects {
            reg.union_rect(*r);
        }
        reg
    }
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
    pub fn clear(&mut self) {
        self.rects.clear();
    }
    pub fn extents(&self) -> Rect {
        let mut e = match self.rects.first() {
            Some(r) => *r,
            None => return Rect::default(),
        };
        for r in &self.rects[1..] {
            e.x1 = e.x1.min(r.x1);
            e.x2 = e.x2.max(r.x2);
            e.y1 = e.y1.min(r.y1);
            e.y2 = e.y2.max(r.y2);
        }
        e
    }
    pub fn translate(&mut self, dx: i32, dy: i32) {
        for r in &mut self.rects {
            r.x1 += dx;
            r.x2 += dx;
            r.y1 += dy;
            r.y2 += dy;
        }
    }
    pub fn translated(&self, dx: i32, dy: i32) -> Region {
        let mut r = self.clone();
        r.translate(dx, dy);
        r
    }
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        self.rects.iter().any(|r| x >= r.x1 && x < r.x2 && y >= r.y1 && y < r.y2)
    }

    /// Generic band sweep: `f(a_in, b_in) -> in_result` decides per elementary cell.
    fn combine(a: &Region, b: &Region, f: impl Fn(bool, bool) -> bool) -> Region {
        // Collect all y boundaries.
        let mut ys: Vec<i32> = Vec::with_capacity((a.rects.len() + b.rects.len()) * 2);
        for r in a.rects.iter().chain(b.rects.iter()) {
            ys.push(r.y1);
            ys.push(r.y2);
        }
        ys.sort_unstable();
        ys.dedup();
        let mut out = Region::new();
        let mut xs: Vec<i32> = Vec::new();
        let mut prev_band: Vec<Rect> = Vec::new();
        for w in ys.windows(2) {
            let (y1, y2) = (w[0], w[1]);
            // x boundaries of all rects spanning this band
            xs.clear();
            for r in a.rects.iter().chain(b.rects.iter()) {
                if r.y1 <= y1 && r.y2 >= y2 {
                    xs.push(r.x1);
                    xs.push(r.x2);
                }
            }
            if xs.is_empty() {
                out.flush_band(&mut prev_band);
                continue;
            }
            xs.sort_unstable();
            xs.dedup();
            let mut band: Vec<Rect> = Vec::new();
            for xw in xs.windows(2) {
                let (x1, x2) = (xw[0], xw[1]);
                let mid_x = x1; // cell is [x1,x2) so any x in it works; use x1
                let in_a = a.rects.iter().any(|r| r.y1 <= y1 && r.y2 >= y2 && r.x1 <= mid_x && r.x2 > mid_x);
                let in_b = b.rects.iter().any(|r| r.y1 <= y1 && r.y2 >= y2 && r.x1 <= mid_x && r.x2 > mid_x);
                if f(in_a, in_b) {
                    // coalesce horizontally
                    if let Some(last) = band.last_mut() {
                        if last.x2 == x1 {
                            last.x2 = x2;
                            continue;
                        }
                    }
                    band.push(Rect { x1, y1, x2, y2 });
                }
            }
            // coalesce vertically with previous band if identical x layout and adjacent
            if !prev_band.is_empty()
                && !band.is_empty()
                && prev_band.len() == band.len()
                && prev_band[0].y2 == y1
                && prev_band.iter().zip(band.iter()).all(|(p, c)| p.x1 == c.x1 && p.x2 == c.x2)
            {
                for p in &mut prev_band {
                    p.y2 = y2;
                }
            } else {
                out.flush_band(&mut prev_band);
                prev_band = band;
            }
        }
        out.flush_band(&mut prev_band);
        out
    }

    fn flush_band(&mut self, band: &mut Vec<Rect>) {
        self.rects.append(band);
    }

    pub fn union(&self, o: &Region) -> Region {
        if self.is_empty() {
            return o.clone();
        }
        if o.is_empty() {
            return self.clone();
        }
        Region::combine(self, o, |a, b| a || b)
    }
    pub fn intersect(&self, o: &Region) -> Region {
        if self.is_empty() || o.is_empty() {
            return Region::new();
        }
        Region::combine(self, o, |a, b| a && b)
    }
    pub fn subtract(&self, o: &Region) -> Region {
        if self.is_empty() || o.is_empty() {
            return self.clone();
        }
        Region::combine(self, o, |a, b| a && !b)
    }
    pub fn union_rect(&mut self, r: Rect) {
        if r.empty() {
            return;
        }
        *self = self.union(&Region::from_rect(r));
    }
    pub fn union_with(&mut self, o: &Region) {
        *self = self.union(o);
    }
    pub fn intersect_with(&mut self, o: &Region) {
        *self = self.intersect(o);
    }
    pub fn subtract_from(&mut self, o: &Region) {
        *self = self.subtract(o);
    }
    pub fn intersect_rect(&self, r: Rect) -> Region {
        self.intersect(&Region::from_rect(r))
    }
    pub fn area(&self) -> i64 {
        self.rects.iter().map(|r| r.width() as i64 * r.height() as i64).sum()
    }
    /// Grow every rectangle by (dx, dy) in all directions (pixman `resize_region`).
    pub fn resized(&self, dx: i32, dy: i32) -> Region {
        let mut out = Region::new();
        for r in &self.rects {
            out.union_rect(Rect { x1: r.x1 - dx, y1: r.y1 - dy, x2: r.x2 + dx, y2: r.y2 + dy });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(r: &Region) -> std::collections::BTreeSet<(i32, i32)> {
        let mut s = std::collections::BTreeSet::new();
        for rc in r.rects() {
            for y in rc.y1..rc.y2 {
                for x in rc.x1..rc.x2 {
                    assert!(s.insert((x, y)), "overlapping rects in {:?}", r);
                }
            }
        }
        s
    }

    #[test]
    fn union_overlap() {
        let a = Region::rect(0, 0, 10, 10);
        let b = Region::rect(5, 5, 10, 10);
        let u = a.union(&b);
        assert_eq!(u.area(), 175);
        assert_eq!(set(&u).len(), 175);
        assert_eq!(u.extents(), Rect::new(0, 0, 15, 15));
    }

    #[test]
    fn subtract_hole() {
        let a = Region::rect(0, 0, 10, 10);
        let b = Region::rect(2, 2, 3, 3);
        let s = a.subtract(&b);
        assert_eq!(s.area(), 91);
        assert!(!s.contains_point(3, 3));
        assert!(s.contains_point(0, 0));
        assert!(s.contains_point(9, 9));
    }

    #[test]
    fn intersect_disjoint() {
        let a = Region::rect(0, 0, 10, 10);
        let b = Region::rect(10, 0, 10, 10);
        assert!(a.intersect(&b).is_empty());
        let u = a.union(&b);
        assert_eq!(u.rects().len(), 1, "adjacent rects coalesce: {:?}", u);
    }

    #[test]
    fn equality_is_set_equality() {
        let a = Region::from_rects(&[Rect::new(0, 0, 4, 4), Rect::new(4, 0, 4, 4)]);
        let b = Region::rect(0, 0, 8, 4);
        assert_eq!(a, b);
        let c = Region::from_rects(&[Rect::new(0, 0, 8, 2), Rect::new(0, 2, 8, 2)]);
        assert_eq!(b, c);
    }

    #[test]
    fn randomized_against_pixel_sets() {
        let mut seed = 12345u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 20) as i32
        };
        for _ in 0..200 {
            let mk = |rnd: &mut dyn FnMut() -> i32| {
                let mut v = Vec::new();
                for _ in 0..3 {
                    v.push(Rect::new(rnd(), rnd(), rnd() + 1, rnd() + 1));
                }
                Region::from_rects(&v)
            };
            let a = mk(&mut rnd);
            let b = mk(&mut rnd);
            let sa = set(&a);
            let sb = set(&b);
            assert_eq!(set(&a.union(&b)), &sa | &sb);
            assert_eq!(set(&a.intersect(&b)), &sa & &sb);
            assert_eq!(set(&a.subtract(&b)), &sa - &sb);
        }
    }
}
