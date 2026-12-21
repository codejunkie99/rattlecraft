//! Selection masks: combination, statistics, and the one function that changes the selection.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// How a new shape changes the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combine {
    New,
    Add,
    Subtract,
    Intersect,
}

/// The names of [`Combine`] in JSON, in the order of the enum.
pub const COMBINE_NAMES: &[&str] = &["new", "add", "subtract", "intersect"];

impl Combine {
    pub fn from_params(p: &Params) -> Result<Self, String> {
        Ok([Self::New, Self::Add, Self::Subtract, Self::Intersect][choice(p, "mode", COMBINE_NAMES, 0)?])
    }
}

/// Reads one of `names`. The result is the index of the name. Upper and lower case are equal.
pub fn choice(p: &Params, key: &str, names: &[&str], default: usize) -> Result<usize, String> {
    let Some(s) = p.str(key)? else { return Ok(default) };
    names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(s))
        .ok_or_else(|| format!("`{key}` must be one of: {}", names.join(", ")))
}

/// `a` × `b` for values where 255 is 1.0, with exact rounding.
#[inline(always)]
pub fn mul(a: u8, b: u8) -> u8 {
    let t = a as u32 * b as u32 + 128;
    ((t + (t >> 8)) >> 8) as u8
}

/// Combines two masks of the same size.
///
/// Partial values multiply: the result of "subtract" is `old × (1 − new)`. The result of
/// "add" is the opposite of the product of the two opposites. So `subtract` and `intersect`
/// with a mask and its inverse give the same result.
pub fn combine(old: &Mask8, new: &Mask8, op: Combine) -> Mask8 {
    match op {
        Combine::New => new.clone_mask(),
        Combine::Add => zip_map(old, new, |a, b| 255 - mul(255 - a, 255 - b)),
        Combine::Subtract => zip_map(old, new, |a, b| mul(a, 255 - b)),
        Combine::Intersect => zip_map(old, new, mul),
    }
}

/// Applies `f` to each pair of values of two masks of the same size.
pub fn zip_map(a: &Mask8, b: &Mask8, f: impl Fn(u8, u8) -> u8 + Sync) -> Mask8 {
    let w = a.w as usize;
    let mut out = vec![0u8; a.data.len()];
    out.par_chunks_mut(w).zip(a.data.par_chunks(w)).zip(b.data.par_chunks(w)).for_each(|((o, a), b)| {
        for ((o, &a), &b) in o.iter_mut().zip(a).zip(b) {
            *o = f(a, b);
        }
    });
    Mask8 { w: a.w, h: a.h, data: out }
}

/// Applies `f` to each value.
pub fn map(m: &Mask8, f: impl Fn(u8) -> u8 + Sync) -> Mask8 {
    let mut out = m.clone_mask();
    out.data.par_chunks_mut(m.w as usize).for_each(|row| row.iter_mut().for_each(|v| *v = f(*v)));
    out
}

pub fn inverse(m: &Mask8) -> Mask8 {
    map(m, |v| 255 - v)
}

/// Makes hard edges: a pixel is selected if at least half of it was selected.
pub fn threshold(m: &Mask8) -> Mask8 {
    map(m, |v| if v >= 128 { 255 } else { 0 })
}

/// The mask in a canvas of `w` x `h` pixels with the same origin. New pixels are not selected.
pub fn fit(m: &Mask8, w: u32, h: u32) -> Mask8 {
    if m.w == w && m.h == h && m.data.len() == w as usize * h as usize {
        return m.clone_mask();
    }
    let mut out = Mask8::new(w, h, 0);
    let n = m.w.min(w) as usize;
    if n > 0 {
        for (d, s) in out.data.chunks_exact_mut(w.max(1) as usize).zip(m.data.chunks_exact(m.w.max(1) as usize)) {
            d[..n].copy_from_slice(&s[..n]);
        }
    }
    out
}

/// Moves a mask by whole pixels inside a canvas of `w` x `h` pixels.
pub fn shift(m: &Mask8, dx: i64, dy: i64, w: u32, h: u32) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let (mw, mh) = (m.w as i64, m.h as i64);
    let x0 = dx.clamp(0, w as i64);
    let x1 = dx.saturating_add(mw).clamp(0, w as i64);
    if x1 <= x0 {
        return out;
    }
    let width = w as usize;
    out.data.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        let sy = y as i64 - dy;
        if sy < 0 || sy >= mh {
            return;
        }
        let s = (sy * mw + x0 - dx) as usize;
        let n = (x1 - x0) as usize;
        row[x0 as usize..x1 as usize].copy_from_slice(&m.data[s..s + n]);
    });
    out
}

/// Position, number of pixels and total coverage of a selection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// `(x, y, w, h)` of the smallest box around all pixels with a value above 0.
    pub bounds: Option<(u32, u32, u32, u32)>,
    /// Number of pixels with a value above 0.
    pub selected: u64,
    /// Sum of all values. Divide by 255 to get the area in pixels.
    pub sum: u64,
    pub max: u8,
}

impl Stats {
    pub fn area(&self) -> f64 {
        self.sum as f64 / 255.0
    }
}

pub fn stats(m: &Mask8) -> Stats {
    struct Row {
        y: usize,
        first: usize,
        last: usize,
        count: u64,
        sum: u64,
        max: u8,
    }
    let rows: Vec<Row> = m
        .data
        .par_chunks(m.w.max(1) as usize)
        .enumerate()
        .filter_map(|(y, row)| {
            let first = row.iter().position(|&v| v > 0)?;
            let last = row.iter().rposition(|&v| v > 0)?;
            let (mut count, mut sum, mut max) = (0u32, 0u32, 0u8);
            // A row has at most 16384 pixels, so the sums fit in 32 bits.
            for &v in &row[first..=last] {
                count += (v > 0) as u32;
                sum += v as u32;
                max = max.max(v);
            }
            Some(Row { y, first, last, count: count as u64, sum: sum as u64, max })
        })
        .collect();
    let (Some(top), Some(bottom)) = (rows.first(), rows.last()) else { return Stats::default() };
    let x0 = rows.iter().map(|r| r.first).min().unwrap_or(0);
    let x1 = rows.iter().map(|r| r.last).max().unwrap_or(0);
    Stats {
        bounds: Some((x0 as u32, top.y as u32, (x1 - x0 + 1) as u32, (bottom.y - top.y + 1) as u32)),
        selected: rows.iter().map(|r| r.count).sum(),
        sum: rows.iter().map(|r| r.sum).sum(),
        max: rows.iter().map(|r| r.max).max().unwrap_or(0),
    }
}

/// The current selection in the size of the document. `None` if there is no selection.
pub fn current(s: &StudioSession) -> Option<Mask8> {
    s.doc.has_selection.then(|| fit(&s.doc.selection, s.doc.w, s.doc.h)).filter(|m| m.data.iter().any(|&v| v > 0))
}

/// The current selection, or an error for a command that needs one.
pub fn required(s: &StudioSession) -> Result<Mask8, String> {
    current(s).ok_or_else(|| "There is no selection. Make a selection first.".into())
}

/// The description of a selection for the caller of a command.
pub fn report(st: &Stats) -> Value {
    match st.bounds {
        None => json!({
            "ok": true, "hasSelection": false, "empty": true, "selected": 0, "area": 0.0, "bounds": null,
            "message": "No pixels are selected",
        }),
        Some((x, y, w, h)) => {
            let mut v = json!({
                "ok": true, "hasSelection": true, "empty": false, "selected": st.selected,
                "area": (st.area() * 100.0).round() / 100.0,
                "bounds": {"x": x, "y": y, "w": w, "h": h},
            });
            if st.max < 128 {
                v["message"] = json!("No pixel is more than 50% selected. The selection edges are not visible.");
            }
            v
        }
    }
}

/// Makes `new` the selection of the document and adds one undo step.
///
/// An empty mask removes the selection, so `has_selection` is never true for an empty
/// selection. If there was no selection before, an empty result changes nothing and adds no
/// undo step.
pub fn commit(s: &mut StudioSession, label: &str, new: Mask8) -> Value {
    let new = if (new.w, new.h) == (s.doc.w, s.doc.h) { new } else { fit(&new, s.doc.w, s.doc.h) };
    let st = stats(&new);
    let old = current(s);
    if st.bounds.is_none() && old.is_none() {
        // A flag without selected pixels is not a selection.
        s.doc.has_selection = false;
        return report(&st);
    }
    s.push_history(label);
    if st.bounds.is_some() {
        s.doc.has_selection = true;
        s.doc.selection = new;
    } else {
        s.doc.has_selection = false;
        s.doc.selection = Mask8::new(1, 1, 0);
        // "Reselect" uses the last selection that had pixels.
        s.v5.select.last = old.map(Arc::new);
    }
    report(&st)
}

/// Combines `new` with the current selection and makes the result the selection.
pub fn commit_combined(s: &mut StudioSession, label: &str, new: Mask8, op: Combine) -> Value {
    let new = if (new.w, new.h) == (s.doc.w, s.doc.h) { new } else { fit(&new, s.doc.w, s.doc.h) };
    let result = match (op, current(s)) {
        (Combine::New, _) | (Combine::Add, None) => new,
        (Combine::Subtract | Combine::Intersect, None) => Mask8::new(s.doc.w, s.doc.h, 0),
        (_, Some(old)) => combine(&old, &new, op),
    };
    commit(s, label, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn mask(w: u32, h: u32, data: &[u8]) -> Mask8 {
        Mask8 { w, h, data: data.to_vec() }
    }

    #[test]
    fn multiplication_is_rounded_exactly() {
        for a in 0..=255u32 {
            for b in 0..=255u32 {
                assert_eq!(mul(a as u8, b as u8) as u32, (a * b * 2 + 255) / 510, "{a} x {b}");
            }
        }
    }

    #[test]
    fn combinations_follow_the_set_rules() {
        let a = mask(4, 1, &[0, 255, 255, 100]);
        let b = mask(4, 1, &[255, 0, 255, 200]);
        assert_eq!(combine(&a, &b, Combine::New).data, b.data);
        assert_eq!(combine(&a, &b, Combine::Add).data[..3], [255, 255, 255]);
        assert_eq!(combine(&a, &b, Combine::Subtract).data[..3], [0, 255, 0]);
        assert_eq!(combine(&a, &b, Combine::Intersect).data[..3], [0, 0, 255]);
        // Partial values: 0.392 and 0.784.
        assert_eq!(combine(&a, &b, Combine::Intersect).data[3], 78);
        assert_eq!(combine(&a, &b, Combine::Subtract).data[3], 22);
        assert_eq!(combine(&a, &b, Combine::Add).data[3], 222);
        // The two rules of De Morgan.
        for (x, y) in [(3u8, 250u8), (128, 128), (200, 90)] {
            let (p, q) = (mask(1, 1, &[x]), mask(1, 1, &[y]));
            let add = combine(&p, &q, Combine::Add);
            let both = combine(&inverse(&p), &inverse(&q), Combine::Intersect);
            assert_eq!(add.data[0], 255 - both.data[0]);
            assert_eq!(combine(&p, &q, Combine::Subtract).data, combine(&p, &inverse(&q), Combine::Intersect).data);
        }
    }

    #[test]
    fn statistics_match_a_direct_count() {
        let mut m = Mask8::new(37, 23, 0);
        m.set(5, 4, 10);
        m.set(30, 4, 255);
        m.set(12, 19, 100);
        let st = stats(&m);
        assert_eq!(st.bounds, Some((5, 4, 26, 16)));
        assert_eq!((st.selected, st.sum, st.max), (3, 365, 255));
        assert_eq!(stats(&Mask8::new(9, 9, 0)), Stats::default());
        assert_eq!(stats(&Mask8::new(9, 3, 255)).bounds, Some((0, 0, 9, 3)));
    }

    #[test]
    fn fit_and_shift_keep_the_pixels_at_their_place() {
        let m = mask(3, 2, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(fit(&m, 2, 3).data, [1, 2, 4, 5, 0, 0]);
        assert_eq!(fit(&m, 4, 2).data, [1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(shift(&m, 1, 1, 3, 2).data, [0, 0, 0, 0, 1, 2]);
        assert_eq!(shift(&m, -2, 0, 3, 2).data, [3, 0, 0, 6, 0, 0]);
        assert_eq!(shift(&m, 40, 0, 3, 2).data, [0; 6]);
        assert_eq!(shift(&m, i64::MIN / 4, i64::MAX / 4, 3, 2).data, [0; 6]);
    }

    #[test]
    fn an_empty_result_removes_the_selection_and_reports_it() {
        let mut s = StudioSession::new_blank("t", 8, 6, Rgba8::white());
        let steps = s.past.len();
        let v = commit(&mut s, "Nothing", Mask8::new(8, 6, 0));
        assert_eq!((v["hasSelection"].as_bool(), v["empty"].as_bool()), (Some(false), Some(true)));
        assert!(!s.doc.has_selection);
        assert_eq!(s.past.len(), steps, "no change, so no undo step");
        let mut m = Mask8::new(8, 6, 0);
        m.set(2, 3, 255);
        let v = commit(&mut s, "Dot", m);
        assert_eq!(v["bounds"], json!({"x": 2, "y": 3, "w": 1, "h": 1}));
        assert_eq!((v["selected"].as_u64(), v["area"].as_f64()), (Some(1), Some(1.0)));
        let v = commit_combined(&mut s, "Subtract", Mask8::new(8, 6, 255), Combine::Subtract);
        assert_eq!(v["empty"], json!(true));
        assert!(!s.doc.has_selection);
        assert_eq!(s.past.len(), steps + 2);
        assert!(s.undo());
        assert!(s.doc.has_selection);
        assert_eq!(s.doc.selection.get(2, 3), 255);
    }

    #[test]
    fn a_weak_selection_gives_a_message() {
        let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
        let v = commit(&mut s, "Weak", Mask8::new(4, 4, 100));
        assert!(s.doc.has_selection);
        assert!(v["message"].as_str().unwrap_or("").contains("50%"));
    }
}
