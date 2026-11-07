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
    /// Build from arbitrary (possibly overlapping) rectangles: one sweep over the y
    /// boundaries with the rectangles active in each band (the C used pixman for this).
    pub fn from_rects(rects: &[Rect]) -> Region {
        let mut rs: Vec<Rect> = rects.iter().copied().filter(|r| !r.empty()).collect();
        if rs.is_empty() {
            return Region::new();
        }
        rs.sort_unstable_by_key(|r| (r.y1, r.x1));
        let mut ys: Vec<i32> = rs.iter().flat_map(|r| [r.y1, r.y2]).collect();
        ys.sort_unstable();
        ys.dedup();
        let mut out = Region::new();
        let mut prev_band: Vec<Rect> = Vec::new();
        let mut band: Vec<Rect> = Vec::new();
        let mut active: Vec<Rect> = Vec::new();
        let mut xs: Vec<(i32, i32)> = Vec::new();
        let mut next = 0;
        for w in ys.windows(2) {
            let (y1, y2) = (w[0], w[1]);
            active.retain(|r| r.y2 > y1);
            while next < rs.len() && rs[next].y1 <= y1 {
                active.push(rs[next]);
                next += 1;
            }
            // every active rect spans the whole band: all y1/y2 are boundaries
            xs.clear();
            xs.extend(active.iter().map(|r| (r.x1, r.x2)));
            xs.sort_unstable();
            band.clear();
            for &(x1, x2) in &xs {
                if let Some(last) = band.last_mut() {
                    if x1 <= last.x2 {
                        last.x2 = last.x2.max(x2);
                        continue;
                    }
                }
                band.push(Rect { x1, y1, x2, y2 });
            }
            out.push_band(&mut prev_band, &mut band, y1, y2);
        }
        out.flush_band(&mut prev_band);
        out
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

    /// Band sweep over two banded regions, `f(a_in, b_in) -> in_result` per elementary
    /// cell. Both inputs are in y-x banded order, so each band of the output takes its
    /// x-intervals from at most one band of each input and merges them in one pass:
    /// O(|a| + |b|) per output band.
    fn combine(a: &Region, b: &Region, f: impl Fn(bool, bool) -> bool) -> Region {
        let ab = bands(&a.rects);
        let bb = bands(&b.rects);
        let mut ys: Vec<i32> = Vec::with_capacity((ab.len() + bb.len()) * 2);
        for (y1, y2, _) in ab.iter().chain(bb.iter()) {
            ys.push(*y1);
            ys.push(*y2);
        }
        ys.sort_unstable();
        ys.dedup();
        let mut out = Region::new();
        let mut prev_band: Vec<Rect> = Vec::new();
        let mut band: Vec<Rect> = Vec::new();
        let (mut ia, mut ib) = (0, 0);
        let empty: &[Rect] = &[];
        for w in ys.windows(2) {
            let (y1, y2) = (w[0], w[1]);
            while ia < ab.len() && ab[ia].1 <= y1 {
                ia += 1;
            }
            while ib < bb.len() && bb[ib].1 <= y1 {
                ib += 1;
            }
            let ra = if ia < ab.len() && ab[ia].0 <= y1 { &a.rects[ab[ia].2.clone()] } else { empty };
            let rb = if ib < bb.len() && bb[ib].0 <= y1 { &b.rects[bb[ib].2.clone()] } else { empty };
            band.clear();
            merge_band(ra, rb, y1, y2, &f, &mut band);
            out.push_band(&mut prev_band, &mut band, y1, y2);
        }
        out.flush_band(&mut prev_band);
        out
    }

    /// Append `band` ([y1, y2)) to the output, merging it into `prev_band` when the x layout
    /// is identical and the bands touch (pixman's vertical coalescing).
    fn push_band(&mut self, prev_band: &mut Vec<Rect>, band: &mut Vec<Rect>, y1: i32, y2: i32) {
        if band.is_empty() {
            self.flush_band(prev_band);
            return;
        }
        if !prev_band.is_empty()
            && prev_band.len() == band.len()
            && prev_band[0].y2 == y1
            && prev_band.iter().zip(band.iter()).all(|(p, c)| p.x1 == c.x1 && p.x2 == c.x2)
        {
            for p in prev_band.iter_mut() {
                p.y2 = y2;
            }
            band.clear();
        } else {
            self.flush_band(prev_band);
            std::mem::swap(prev_band, band);
        }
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
    /// Grow every rectangle by (dx, dy) in all directions (pixman `resize_region`): one
    /// union per band rather than per rectangle.
    pub fn resized(&self, dx: i32, dy: i32) -> Region {
        let mut out = Region::new();
        for (y1, y2, range) in bands(&self.rects) {
            let mut band = Region::new();
            for r in &self.rects[range] {
                let g = Rect { x1: r.x1 - dx, y1: y1 - dy, x2: r.x2 + dx, y2: y2 + dy };
                if let Some(last) = band.rects.last_mut() {
                    if g.x1 <= last.x2 {
                        last.x2 = last.x2.max(g.x2);
                        continue;
                    }
                }
                band.rects.push(g);
            }
            out.union_with(&band);
        }
        out
    }
}

/// Split a banded rect list into its bands: `(y1, y2, index range)`.
fn bands(rects: &[Rect]) -> Vec<(i32, i32, std::ops::Range<usize>)> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < rects.len() {
        let (y1, y2) = (rects[i].y1, rects[i].y2);
        let start = i;
        while i < rects.len() && rects[i].y1 == y1 && rects[i].y2 == y2 {
            i += 1;
        }
        v.push((y1, y2, start..i));
    }
    v
}

/// Merge two sorted, non-overlapping interval lists for one band with `f`, coalescing
/// horizontally.
fn merge_band(ra: &[Rect], rb: &[Rect], y1: i32, y2: i32, f: &impl Fn(bool, bool) -> bool, band: &mut Vec<Rect>) {
    let (mut ia, mut ib) = (0, 0);
    let mut x = i32::MAX;
    if let Some(r) = ra.first() {
        x = x.min(r.x1);
    }
    if let Some(r) = rb.first() {
        x = x.min(r.x1);
    }
    loop {
        while ia < ra.len() && ra[ia].x2 <= x {
            ia += 1;
        }
        while ib < rb.len() && rb[ib].x2 <= x {
            ib += 1;
        }
        if ia == ra.len() && ib == rb.len() {
            break;
        }
        let in_a = ia < ra.len() && ra[ia].x1 <= x;
        let in_b = ib < rb.len() && rb[ib].x1 <= x;
        let mut next = i32::MAX;
        if ia < ra.len() {
            next = next.min(if in_a { ra[ia].x2 } else { ra[ia].x1 });
        }
        if ib < rb.len() {
            next = next.min(if in_b { rb[ib].x2 } else { rb[ib].x1 });
        }
        if f(in_a, in_b) {
            if let Some(last) = band.last_mut() {
                if last.x2 == x {
                    last.x2 = next;
                    x = next;
                    continue;
                }
            }
            band.push(Rect { x1: x, y1, x2: next, y2 });
        }
        x = next;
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
            // banded invariant: sorted by (y1, x1), bands share y1/y2, no touching rects
            for reg in [&a, &b, &a.union(&b), &a.subtract(&b), &a.resized(2, 1)] {
                for w in reg.rects().windows(2) {
                    let (p, c) = (w[0], w[1]);
                    assert!((p.y1, p.x1) < (c.y1, c.x1), "order {:?}", reg);
                    if p.y1 == c.y1 {
                        assert_eq!(p.y2, c.y2, "band {:?}", reg);
                        assert!(p.x2 < c.x1, "coalesce {:?}", reg);
                    }
                }
            }
            // resized == union of grown rects
            let grown: Vec<Rect> = a.rects().iter().map(|r| Rect { x1: r.x1 - 2, y1: r.y1 - 1, x2: r.x2 + 2, y2: r.y2 + 1 }).collect();
            assert_eq!(set(&a.resized(2, 1)), set(&Region::from_rects(&grown)));
        }
    }

    #[test]
    fn from_rects_many() {
        let mut seed = 777u64;
        let mut rnd = |m: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m as u64) as i32
        };
        for _ in 0..50 {
            let v: Vec<Rect> = (0..40).map(|_| Rect::new(rnd(60), rnd(60), rnd(15) + 1, rnd(15) + 1)).collect();
            let fast = Region::from_rects(&v);
            let mut slow = Region::new();
            for r in &v {
                slow = slow.union(&Region::from_rect(*r));
            }
            assert_eq!(fast, slow);
            assert_eq!(set(&fast).len() as i64, fast.area());
        }
    }
}
