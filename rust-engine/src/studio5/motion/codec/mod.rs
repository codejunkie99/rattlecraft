//! Writers for animated images, video files and sprite sheets.

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

pub mod anim;
pub mod gif;
pub mod png;
pub mod video;

/// A box of pixels: left, top, width, height.
pub type Area = (u32, u32, u32, u32);

/// The smallest box around all pixels for which `differs` is true.
pub fn changed_area(a: &Surface, b: &Surface, differs: impl Fn(&[u8], &[u8]) -> bool + Sync) -> Option<Area> {
    let row = a.w as usize * 4;
    let rows: Vec<Option<(u32, u32)>> = a
        .data
        .par_chunks(row)
        .zip(b.data.par_chunks(row))
        .map(|(p, q)| {
            let test = |x: &usize| differs(&p[x * 4..][..4], &q[x * 4..][..4]);
            let first = (0..a.w as usize).find(test)?;
            let last = (0..a.w as usize).rev().find(test)?;
            Some((first as u32, last as u32))
        })
        .collect();
    let top = rows.iter().position(Option::is_some)?;
    let bottom = rows.iter().rposition(Option::is_some)?;
    let left = rows.iter().flatten().map(|r| r.0).min()?;
    let right = rows.iter().flatten().map(|r| r.1).max()?;
    Some((left, top as u32, right - left + 1, (bottom - top) as u32 + 1))
}

pub fn union(a: Area, b: Area) -> Area {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
}

pub fn crop(s: &Surface, (x, y, w, h): Area) -> Surface {
    let data = png::rows(s, x, y, w, h, png::Color::Rgba);
    Surface { w, h, fmt: s.fmt, data }
}
