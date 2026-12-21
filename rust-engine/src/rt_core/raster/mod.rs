// AUTO-GENERATED from crates/raster (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Bounded RGBA8 pixel surface and 8-bit grayscale mask storage with safe
/// transforms, cropping, canvas resizing, and bilinear/nearest resampling (L0).

use std::vec::Vec;
use crate::rt_core::color::{PixelFormat, Rgba8, lerp_u8};
use crate::rt_core::shims::{copy_run, fill_bytes};
use crate::rt_core::geom::{Anchor, MAX_DIM, Rect, bilinear_sample, canvas_resize_offset, clamp_u32, nearest_coord};

#[derive(Clone, Debug)]
pub struct Surface {
    pub w: u32,
    pub h: u32,
    pub fmt: PixelFormat,
    /// Tightly packed RGBA8 buffer (`len == w * h * 4`).
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Mask8 {
    pub w: u32,
    pub h: u32,
    /// Tightly packed 8-bit alpha/selection mask (`len == w * h`).
    pub data: Vec<u8>,
}

/// Safe byte index for `(x, y)` inside an RGBA8 surface of width `w`.
pub fn rgba_index(w: u32, x: u32, y: u32) -> usize {
    ((y as usize) * (w as usize) + (x as usize)) * 4
}

pub fn fill_rgba_span(buf: &mut [u8], start: usize, byte_len: usize, c: Rgba8) {
    if byte_len < 4 {
        return;
    }
    if c.r == c.g && c.g == c.b && c.b == c.a {
        fill_bytes(&mut buf[start..start + byte_len], c.r);
        return;
    }
    buf[start] = c.r;
    buf[start + 1] = c.g;
    buf[start + 2] = c.b;
    buf[start + 3] = c.a;
    let mut filled: usize = 4;
    while filled < byte_len {
        let rem = byte_len - filled;
        let step = if filled < rem { filled } else { rem };
        copy_run(buf, start, start + filled, step);
        filled += step;
    }
}

impl Surface {
    pub fn new(raw_w: u32, raw_h: u32, bg: Rgba8) -> Surface {
        let w = clamp_u32(raw_w, 1, MAX_DIM);
        let h = clamp_u32(raw_h, 1, MAX_DIM);
        let total: usize = (w as usize) * (h as usize) * 4;
        let mut data: Vec<u8> = vec![0; total];
        if bg.r != 0 || bg.g != 0 || bg.b != 0 || bg.a != 0 {
            fill_rgba_span(data.as_mut_slice(), 0, total, bg);
        }
        Surface {
            w,
            h,
            fmt: PixelFormat::rgba8(),
            data,
        }
    }

    pub fn blank(w: u32, h: u32) -> Surface {
        Surface::new(w, h, Rgba8::transparent())
    }

    pub fn clone_surface(&self) -> Surface {
        let mut data = Vec::with_capacity(self.data.len());
        data.extend_from_slice(self.data.as_slice());
        Surface {
            w: self.w,
            h: self.h,
            fmt: self.fmt,
            data,
        }
    }

    pub fn get_pixel(&self, x: u32, y: u32) -> Rgba8 {
        if x >= self.w || y >= self.h {
            return Rgba8::transparent();
        }
        let i = rgba_index(self.w, x, y);
        let s = self.data.as_slice();
        if i + 3 >= s.len() {
            return Rgba8::transparent();
        }
        Rgba8 { r: s[i], g: s[i + 1], b: s[i + 2], a: s[i + 3] }
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, c: Rgba8) {
        if x >= self.w || y >= self.h {
            return;
        }
        let i = rgba_index(self.w, x, y);
        let s = self.data.as_mut_slice();
        if i + 3 >= s.len() {
            return;
        }
        s[i] = c.r;
        s[i + 1] = c.g;
        s[i + 2] = c.b;
        s[i + 3] = c.a;
    }

    pub fn blend_pixel_over(&mut self, x: u32, y: u32, c: Rgba8, mask: u8) {
        let a = ((c.a as u32) * (mask as u32) + 127u32) / 255u32;
        if a == 0 || x >= self.w || y >= self.h {
            return;
        }
        let dst = self.get_pixel(x, y);
        let out_a = a + (((dst.a as u32) * (255u32 - a) + 127u32) / 255u32);
        if out_a == 0 {
            return;
        }
        let sa = a as u8;
        let nr = lerp_u8(dst.r, c.r, sa);
        let ng = lerp_u8(dst.g, c.g, sa);
        let nb = lerp_u8(dst.b, c.b, sa);
        self.set_pixel(x, y, Rgba8 { r: nr, g: ng, b: nb, a: out_a as u8 });
    }

    pub fn fill_all(&mut self, c: Rgba8) {
        let len = self.data.len();
        fill_rgba_span(self.data.as_mut_slice(), 0, len, c);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Rgba8) {
        let cr = crate::rt_core::geom::clamp_rect(self.w, self.h, r);
        let row_bytes = (cr.w as usize) * 4;
        if row_bytes == 0 || cr.h == 0 {
            return;
        }
        let mut y = cr.y;
        let y_end = cr.y + cr.h;
        while y < y_end {
            let start = rgba_index(self.w, cr.x, y);
            fill_rgba_span(self.data.as_mut_slice(), start, row_bytes, c);
            y += 1;
        }
    }

    pub fn flip_h(&mut self) {
        let mut y: u32 = 0;
        while y < self.h {
            let mut x: u32 = 0;
            let half = self.w / 2;
            while x < half {
                let rx = self.w - 1 - x;
                let a = self.get_pixel(x, y);
                let b = self.get_pixel(rx, y);
                self.set_pixel(x, y, b);
                self.set_pixel(rx, y, a);
                x += 1;
            }
            y += 1;
        }
    }

    pub fn flip_v(&mut self) {
        let mut y: u32 = 0;
        let half = self.h / 2;
        while y < half {
            let ry = self.h - 1 - y;
            let mut x: u32 = 0;
            while x < self.w {
                let a = self.get_pixel(x, y);
                let b = self.get_pixel(x, ry);
                self.set_pixel(x, y, b);
                self.set_pixel(x, ry, a);
                x += 1;
            }
            y += 1;
        }
    }

    pub fn rotate_90_cw(&self) -> Surface {
        let mut out = Surface::blank(self.h, self.w);
        let mut y: u32 = 0;
        while y < self.h {
            let mut x: u32 = 0;
            while x < self.w {
                let p = self.get_pixel(x, y);
                out.set_pixel(self.h - 1 - y, x, p);
                x += 1;
            }
            y += 1;
        }
        out
    }

    pub fn rotate_90_ccw(&self) -> Surface {
        let mut out = Surface::blank(self.h, self.w);
        let mut y: u32 = 0;
        while y < self.h {
            let mut x: u32 = 0;
            while x < self.w {
                let p = self.get_pixel(x, y);
                out.set_pixel(y, self.w - 1 - x, p);
                x += 1;
            }
            y += 1;
        }
        out
    }

    pub fn rotate_180(&mut self) {
        self.flip_h();
        self.flip_v();
    }

    pub fn crop(&self, r: Rect) -> Surface {
        let cr = crate::rt_core::geom::clamp_rect(self.w, self.h, r);
        let nw = if cr.w == 0 { 1 } else { cr.w };
        let nh = if cr.h == 0 { 1 } else { cr.h };
        let mut out = Surface::blank(nw, nh);
        let mut y: u32 = 0;
        while y < cr.h {
            let mut x: u32 = 0;
            while x < cr.w {
                out.set_pixel(x, y, self.get_pixel(cr.x + x, cr.y + y));
                x += 1;
            }
            y += 1;
        }
        out
    }

    pub fn resize_canvas(&self, new_w: u32, new_h: u32, anchor: Anchor, bg: Rgba8) -> Surface {
        let nw = clamp_u32(new_w, 1, MAX_DIM);
        let nh = clamp_u32(new_h, 1, MAX_DIM);
        let mut out = Surface::new(nw, nh, bg);
        let off = canvas_resize_offset(self.w, self.h, nw, nh, anchor);
        let mut y: u32 = 0;
        while y < self.h {
            let dy = (y as i64) + (off.y as i64);
            if dy >= 0 && dy < (nh as i64) {
                let mut x: u32 = 0;
                while x < self.w {
                    let dx = (x as i64) + (off.x as i64);
                    if dx >= 0 && dx < (nw as i64) {
                        out.set_pixel(dx as u32, dy as u32, self.get_pixel(x, y));
                    }
                    x += 1;
                }
            }
            y += 1;
        }
        out
    }

    pub fn resample_nearest(&self, new_w: u32, new_h: u32) -> Surface {
        let nw = clamp_u32(new_w, 1, MAX_DIM);
        let nh = clamp_u32(new_h, 1, MAX_DIM);
        let mut out = Surface::blank(nw, nh);
        let mut y: u32 = 0;
        while y < nh {
            let sy = nearest_coord(y, nh, self.h);
            let mut x: u32 = 0;
            while x < nw {
                let sx = nearest_coord(x, nw, self.w);
                out.set_pixel(x, y, self.get_pixel(sx, sy));
                x += 1;
            }
            y += 1;
        }
        out
    }

    pub fn resample_bilinear(&self, new_w: u32, new_h: u32) -> Surface {
        let nw = clamp_u32(new_w, 1, MAX_DIM);
        let nh = clamp_u32(new_h, 1, MAX_DIM);
        let mut out = Surface::blank(nw, nh);
        let mut y: u32 = 0;
        while y < nh {
            let mut x: u32 = 0;
            while x < nw {
                let bs = bilinear_sample(x, y, nw, nh, self.w, self.h);
                let p00 = self.get_pixel(bs.x0, bs.y0);
                let p10 = self.get_pixel(bs.x1, bs.y0);
                let p01 = self.get_pixel(bs.x0, bs.y1);
                let p11 = self.get_pixel(bs.x1, bs.y1);
                let r = (bs.w00 * (p00.r as u32) + bs.w10 * (p10.r as u32) + bs.w01 * (p01.r as u32) + bs.w11 * (p11.r as u32) + 32768u32) / 65536u32;
                let g = (bs.w00 * (p00.g as u32) + bs.w10 * (p10.g as u32) + bs.w01 * (p01.g as u32) + bs.w11 * (p11.g as u32) + 32768u32) / 65536u32;
                let b = (bs.w00 * (p00.b as u32) + bs.w10 * (p10.b as u32) + bs.w01 * (p01.b as u32) + bs.w11 * (p11.b as u32) + 32768u32) / 65536u32;
                let a = (bs.w00 * (p00.a as u32) + bs.w10 * (p10.a as u32) + bs.w01 * (p01.a as u32) + bs.w11 * (p11.a as u32) + 32768u32) / 65536u32;
                out.set_pixel(x, y, Rgba8 { r: r as u8, g: g as u8, b: b as u8, a: a as u8 });
                x += 1;
            }
            y += 1;
        }
        out
    }

    /// Computes tight bounding box of non-transparent pixels (`a > 0`).
    pub fn opaque_bounds(&self) -> Rect {
        let mut min_x = self.w;
        let mut min_y = self.h;
        let mut max_x: u32 = 0;
        let mut max_y: u32 = 0;
        let mut found = false;
        let mut y: u32 = 0;
        while y < self.h {
            let mut x: u32 = 0;
            while x < self.w {
                if self.get_pixel(x, y).a > 0 {
                    if !found {
                        min_x = x;
                        max_x = x;
                        min_y = y;
                        max_y = y;
                        found = true;
                    } else {
                        if x < min_x { min_x = x; }
                        if x > max_x { max_x = x; }
                        if y < min_y { min_y = y; }
                        if y > max_y { max_y = y; }
                    }
                }
                x += 1;
            }
            y += 1;
        }
        if !found {
            Rect::empty()
        } else {
            Rect { x: min_x, y: min_y, w: max_x - min_x + 1, h: max_y - min_y + 1 }
        }
    }
}

impl Mask8 {
    pub fn new(raw_w: u32, raw_h: u32, val: u8) -> Mask8 {
        let w = clamp_u32(raw_w, 1, MAX_DIM);
        let h = clamp_u32(raw_h, 1, MAX_DIM);
        let total = (w as usize) * (h as usize);
        let mut data: Vec<u8> = vec![0; total];
        if val != 0 {
            fill_bytes(data.as_mut_slice(), val);
        }
        Mask8 { w, h, data }
    }

    pub fn clone_mask(&self) -> Mask8 {
        let mut data = Vec::with_capacity(self.data.len());
        data.extend_from_slice(self.data.as_slice());
        Mask8 { w: self.w, h: self.h, data }
    }

    pub fn get(&self, x: u32, y: u32) -> u8 {
        if x >= self.w || y >= self.h {
            return 0;
        }
        let idx = (y as usize) * (self.w as usize) + (x as usize);
        if idx >= self.data.len() { 0 } else { self.data[idx] }
    }

    pub fn set(&mut self, x: u32, y: u32, v: u8) {
        if x >= self.w || y >= self.h {
            return;
        }
        let idx = (y as usize) * (self.w as usize) + (x as usize);
        let s = self.data.as_mut_slice();
        if idx < s.len() {
            s[idx] = v;
        }
    }

    pub fn invert(&mut self) {
        let s = self.data.as_mut_slice();
        let mut i: usize = 0;
        while i < s.len() {
            s[i] = 255u8 - s[i];
            i += 1;
        }
    }

    pub fn fill(&mut self, val: u8) {
        fill_bytes(self.data.as_mut_slice(), val);
    }

    pub fn count_selected(&self) -> u64 {
        let s = self.data.as_slice();
        let mut count: u64 = 0;
        let mut i: usize = 0;
        while i < s.len() {
            if s[i] > 0 {
                count += 1;
            }
            i += 1;
        }
        count
    }
}
