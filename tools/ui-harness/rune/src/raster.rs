//! The pixel surface: anti-aliased fills, rounded boxes, shadows and images.
//!
//! All coordinates in this module are device pixels.

use crate::path::Point;
use crate::shape::PixelData;
use crate::style::ImageFilter;

/// Horizontal lines for each pixel row. The coverage along a line is exact.
const SUB_LINES: usize = 16;

/// An area of whole pixels: `x0..x1` and `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Area {
    pub fn intersect(self, o: Area) -> Area {
        Area { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }

    pub fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// A box with rounded corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoundBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub radius: f32,
}

impl RoundBox {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> Self {
        let limit = ((x1 - x0).min(y1 - y0) * 0.5).max(0.0);
        Self { x0, y0, x1, y1, radius: radius.clamp(0.0, limit) }
    }

    pub fn area(&self) -> Area {
        Area { x0: self.x0.floor() as i32, y0: self.y0.floor() as i32, x1: self.x1.ceil() as i32, y1: self.y1.ceil() as i32 }
    }

    /// The part of the pixel at (x, y) that the box covers.
    fn coverage(&self, x: i32, y: i32) -> f32 {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let r = self.radius;
        let cx = px.clamp(self.x0 + r, (self.x1 - r).max(self.x0 + r));
        let cy = py.clamp(self.y0 + r, (self.y1 - r).max(self.y0 + r));
        let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
        if dx > 0.0 && dy > 0.0 {
            // The distance to the arc is a good value for the coverage of a corner pixel.
            (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
        } else {
            let h = (px + 0.5).min(self.x1) - (px - 0.5).max(self.x0);
            let v = (py + 0.5).min(self.y1) - (py - 0.5).max(self.y0);
            h.clamp(0.0, 1.0) * v.clamp(0.0, 1.0)
        }
    }

    /// The columns in which all pixels of the row `y` have full coverage.
    fn solid_span(&self, y: i32) -> (i32, i32) {
        let py = y as f32;
        if py < self.y0 || py + 1.0 > self.y1 {
            return (0, 0);
        }
        let in_corner = py < self.y0 + self.radius || py + 1.0 > self.y1 - self.radius;
        let inset = if in_corner { self.radius } else { 0.0 };
        ((self.x0 + inset).ceil() as i32, (self.x1 - inset).floor() as i32)
    }
}

/// The visible area: a rectangle of pixels and the rounded boxes that cut it.
#[derive(Clone, Debug)]
pub(crate) struct Clip {
    pub area: Area,
    pub rounded: Vec<RoundBox>,
}

impl Clip {
    fn coverage(&self, x: i32, y: i32) -> f32 {
        self.rounded.iter().map(|b| b.coverage(x, y)).product()
    }
}

/// An sRGB encoded color with straight alpha.
pub(crate) type Paint = [f32; 4];

pub(crate) struct Surface {
    pub width: usize,
    pub height: usize,
    /// RGBA. The alpha is always 255, because a window has no transparent pixels.
    pub data: Vec<u8>,
}

impl Surface {
    pub fn new(width: usize, height: usize, background: Paint) -> Self {
        let byte = |v: f32| (v * 255.0).round() as u8;
        let pixel = [byte(background[0]), byte(background[1]), byte(background[2]), 255];
        Self { width, height, data: pixel.repeat(width * height) }
    }

    pub fn area(&self) -> Area {
        Area { x0: 0, y0: 0, x1: self.width as i32, y1: self.height as i32 }
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    /// Puts a color over one pixel. The two products are rounded separately, as in a surface
    /// with 8 bits for each premultiplied channel.
    fn blend(&mut self, index: usize, color: [f32; 3], alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let keep = 1.0 - alpha;
        for (channel, value) in self.data[index..index + 3].iter_mut().zip(color) {
            let source = (value * alpha * 255.0).round();
            *channel = (source + (*channel as f32 * keep).round()).min(255.0) as u8;
        }
    }

    /// Fills polygons with the non-zero rule.
    pub fn fill_polygons(&mut self, polygons: &[Vec<Point>], paint: Paint, clip: &Clip) {
        if paint[3] <= 0.0 {
            return;
        }
        let color = [paint[0], paint[1], paint[2]];
        let width = self.width;
        rasterize(polygons, clip.area.intersect(self.area()), |y, x0, coverage| {
            for (i, &c) in coverage.iter().enumerate() {
                if c > 0.002 {
                    let x = x0 + i as i32;
                    let alpha = paint[3] * c.min(1.0) * clip.coverage(x, y);
                    self.blend((y as usize * width + x as usize) * 4, color, alpha);
                }
            }
        });
    }

    /// Draws a glyph or an icon from a coverage mask.
    pub fn draw_mask(&mut self, mask: &Mask, dx: i32, dy: i32, paint: Paint, clip: &Clip) {
        let target = Area { x0: mask.x + dx, y0: mask.y + dy, x1: mask.x + dx + mask.width as i32, y1: mask.y + dy + mask.height as i32 };
        let area = target.intersect(clip.area).intersect(self.area());
        let color = [paint[0], paint[1], paint[2]];
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let c = mask.coverage[(y - target.y0) as usize * mask.width + (x - target.x0) as usize];
                if c > 0.002 {
                    let alpha = paint[3] * c.min(1.0) * clip.coverage(x, y);
                    self.blend((y as usize * self.width + x as usize) * 4, color, alpha);
                }
            }
        }
    }

    pub fn fill_box(&mut self, shape: RoundBox, paint: Paint, clip: &Clip) {
        self.fill_with(shape.area(), paint, clip, |y| shape.solid_span(y), |x, y| shape.coverage(x, y));
    }

    /// Fills the area between two boxes: a border.
    pub fn fill_ring(&mut self, outer: RoundBox, inner: RoundBox, paint: Paint, clip: &Clip) {
        let has_hole = inner.x1 > inner.x0 && inner.y1 > inner.y0;
        let ring = |x: i32, y: i32| {
            let hole = if has_hole { inner.coverage(x, y) } else { 0.0 };
            (outer.coverage(x, y) - hole).max(0.0)
        };
        let area = outer.area().intersect(clip.area).intersect(self.area());
        let color = [paint[0], paint[1], paint[2]];
        for y in area.y0..area.y1 {
            // The inside of the box is empty. It can be large, so the loop jumps over it.
            let (s0, s1) = if has_hole { inner.solid_span(y) } else { (0, 0) };
            let (skip0, skip1) = if s0 < s1 { (s0.clamp(area.x0, area.x1), s1.clamp(area.x0, area.x1)) } else { (area.x1, area.x1) };
            for x in (area.x0..skip0).chain(skip1..area.x1) {
                let alpha = paint[3] * ring(x, y) * clip.coverage(x, y);
                self.blend((y as usize * self.width + x as usize) * 4, color, alpha);
            }
        }
    }

    fn fill_with(
        &mut self,
        area: Area,
        paint: Paint,
        clip: &Clip,
        solid: impl Fn(i32) -> (i32, i32),
        coverage: impl Fn(i32, i32) -> f32,
    ) {
        if paint[3] <= 0.0 {
            return;
        }
        let area = area.intersect(clip.area).intersect(self.area());
        let color = [paint[0], paint[1], paint[2]];
        for y in area.y0..area.y1 {
            let (s0, s1) = solid(y);
            for x in area.x0..area.x1 {
                let inside = x >= s0 && x < s1;
                let c = if inside { 1.0 } else { coverage(x, y) };
                let alpha = paint[3] * c * if clip.rounded.is_empty() { 1.0 } else { clip.coverage(x, y) };
                self.blend((y as usize * self.width + x as usize) * 4, color, alpha);
            }
        }
    }

    /// Draws the shadow of a box: the box after a Gaussian blur with the standard deviation
    /// `sigma`.
    pub fn draw_shadow(&mut self, shape: RoundBox, sigma: f32, paint: Paint, clip: &Clip) {
        if sigma < 0.5 {
            self.fill_box(shape, paint, clip);
            return;
        }
        let reach = sigma * 3.2;
        let area = RoundBox::new(shape.x0 - reach, shape.y0 - reach, shape.x1 + reach, shape.y1 + reach, 0.0)
            .area()
            .intersect(clip.area)
            .intersect(self.area());
        if area.is_empty() {
            return;
        }
        // The shadow is smooth, so a coarse grid with linear interpolation is exact enough.
        let step = (sigma / 6.0).max(1.0);
        let columns = ((area.x1 - area.x0) as f32 / step).ceil() as usize + 2;
        let rows = ((area.y1 - area.y0) as f32 / step).ceil() as usize + 2;
        let grid = shadow_grid(&shape, sigma, [area.x0 as f32 + 0.5, area.y0 as f32 + 0.5], step, columns, rows);
        let color = [paint[0], paint[1], paint[2]];
        for y in area.y0..area.y1 {
            let gy = (y - area.y0) as f32 / step;
            let (j, fy) = (gy as usize, gy.fract());
            for x in area.x0..area.x1 {
                let gx = (x - area.x0) as f32 / step;
                let (i, fx) = (gx as usize, gx.fract());
                let at = |i: usize, j: usize| grid[j * columns + i];
                let top = at(i, j) * (1.0 - fx) + at(i + 1, j) * fx;
                let bottom = at(i, j + 1) * (1.0 - fx) + at(i + 1, j + 1) * fx;
                let alpha = paint[3] * (top * (1.0 - fy) + bottom * fy) * clip.coverage(x, y);
                self.blend((y as usize * self.width + x as usize) * 4, color, alpha);
            }
        }
    }

    /// Draws an image into the box `x0, y0, x1, y1`.
    pub fn draw_image(&mut self, image: &PixelData, target: [f32; 4], filter: ImageFilter, clip: &Clip) {
        let [x0, y0, x1, y1] = target;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // Rune takes smaller copies when it scales a picture down. Without them thin lines disappear.
        let small = image.width as f32 >= 2.0 * (x1 - x0) && image.height as f32 >= 2.0 * (y1 - y0);
        if filter == ImageFilter::Linear && small && image.width > 1 && image.height > 1 {
            return self.draw_image(&half(image), target, filter, clip);
        }
        let area = RoundBox::new(x0, y0, x1, y1, 0.0).area().intersect(clip.area).intersect(self.area());
        let (w, h) = (image.width as usize, image.height as usize);
        let (sx, sy) = (w as f32 / (x1 - x0), h as f32 / (y1 - y0));
        let texel = |x: usize, y: usize| -> [f32; 4] {
            let i = (y * w + x) * 4;
            let p = &image.rgba[i..i + 4];
            let a = p[3] as f32 / 255.0;
            [p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a]
        };
        for y in area.y0..area.y1 {
            let v = (y as f32 + 0.5 - y0) * sy;
            for x in area.x0..area.x1 {
                let u = (x as f32 + 0.5 - x0) * sx;
                let [r, g, b, a] = match filter {
                    ImageFilter::Nearest => texel((u as usize).min(w - 1), (v as usize).min(h - 1)),
                    ImageFilter::Linear => {
                        let (cu, cv) = ((u - 0.5).clamp(0.0, (w - 1) as f32), (v - 0.5).clamp(0.0, (h - 1) as f32));
                        let (i, j) = (cu as usize, cv as usize);
                        let (fx, fy) = (cu.fract(), cv.fract());
                        let (i1, j1) = ((i + 1).min(w - 1), (j + 1).min(h - 1));
                        let (p00, p10, p01, p11) = (texel(i, j), texel(i1, j), texel(i, j1), texel(i1, j1));
                        std::array::from_fn(|k| {
                            (p00[k] * (1.0 - fx) + p10[k] * fx) * (1.0 - fy) + (p01[k] * (1.0 - fx) + p11[k] * fx) * fy
                        })
                    }
                };
                if a > 0.0 {
                    let alpha = a * clip.coverage(x, y);
                    self.blend((y as usize * self.width + x as usize) * 4, [r / a, g / a, b / a], alpha);
                }
            }
        }
    }
}

impl Surface {
    /// Copies an opaque picture through a transform. `source` gives the position in `from` for a position here.
    pub fn draw_turned(&mut self, from: &Surface, area: Area, clip: &Clip, source: impl Fn(f32, f32) -> Option<[f32; 2]>) {
        let area = area.intersect(clip.area).intersect(self.area());
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let Some([u, v]) = source(x as f32 + 0.5, y as f32 + 0.5) else { continue };
                let c = from.pixel((u as usize).min(from.width - 1), (v as usize).min(from.height - 1));
                self.blend((y as usize * self.width + x as usize) * 4, c.map(|c| c as f32 / 255.0), clip.coverage(x, y));
            }
        }
    }
}

/// The picture with half of its width and height. The mean uses alpha, so hidden colors have no influence.
fn half(p: &PixelData) -> PixelData {
    let (pw, ph) = (p.width as usize, p.height as usize);
    let (w, h) = (pw.div_ceil(2), ph.div_ceil(2));
    let mut rgba = vec![0u8; w * h * 4];
    for (i, o) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w * 2, i / w * 2);
        let mut sum = [0u32; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let c = &p.rgba[((y + dy).min(ph - 1) * pw + (x + dx).min(pw - 1)) * 4..][..4];
            let a = c[3] as u32;
            (0..3).for_each(|k| sum[k] += c[k] as u32 * a);
            sum[3] += a;
        }
        if sum[3] > 0 {
            (0..3).for_each(|k| o[k] = ((sum[k] + sum[3] / 2) / sum[3]) as u8);
            o[3] = ((sum[3] + 2) / 4) as u8;
        }
    }
    PixelData { width: w as u32, height: h as u32, rgba }
}

/// The integral of the normal distribution. The largest error is 2e-7 (Abramowitz and Stegun,
/// formula 7.1.26).
fn normal_cdf(x: f32) -> f32 {
    let z = x.abs() as f64 / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t * (0.254_829_592 + t * (-0.284_496_736 + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = 1.0 - poly * (-z * z).exp();
    (if x >= 0.0 { 0.5 + 0.5 * erf } else { 0.5 - 0.5 * erf }) as f32
}

/// Values of the blurred box at the points of a grid.
fn shadow_grid(shape: &RoundBox, sigma: f32, origin: Point, step: f32, columns: usize, rows: usize) -> Vec<f32> {
    // The rows between the corners have the same width. The rows in the corners are bands with
    // a different width.
    let r = shape.radius;
    let mut bands = vec![(shape.y0 + r, shape.y1 - r, 0.0f32)];
    let count = (r.ceil() as usize).min(24);
    for k in 0..count {
        let (a, b) = (r * k as f32 / count as f32, r * (k + 1) as f32 / count as f32);
        let mid = r - (a + b) * 0.5;
        let inset = r - (r * r - mid * mid).max(0.0).sqrt();
        bands.push((shape.y0 + a, shape.y0 + b, inset));
        bands.push((shape.y1 - b, shape.y1 - a, inset));
    }
    let mut grid = vec![0.0f32; columns * rows];
    for (top, bottom, inset) in bands {
        let across: Vec<f32> = (0..columns)
            .map(|i| {
                let x = origin[0] + i as f32 * step;
                normal_cdf((shape.x1 - inset - x) / sigma) - normal_cdf((shape.x0 + inset - x) / sigma)
            })
            .collect();
        for j in 0..rows {
            let y = origin[1] + j as f32 * step;
            let down = normal_cdf((bottom - y) / sigma) - normal_cdf((top - y) / sigma);
            for (cell, a) in grid[j * columns..(j + 1) * columns].iter_mut().zip(&across) {
                *cell += a * down;
            }
        }
    }
    grid
}

/// A small coverage image, for example of a glyph.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mask {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    pub coverage: Vec<f32>,
}

impl Mask {
    pub fn from_polygons(polygons: &[Vec<Point>]) -> Self {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in polygons.iter().flatten() {
            b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        }
        if b[0] > b[2] {
            return Self::default();
        }
        let area = Area { x0: b[0].floor() as i32, y0: b[1].floor() as i32, x1: b[2].ceil() as i32 + 1, y1: b[3].ceil() as i32 + 1 };
        let (width, height) = ((area.x1 - area.x0) as usize, (area.y1 - area.y0) as usize);
        let mut coverage = vec![0.0; width * height];
        rasterize(polygons, area, |y, x0, row| {
            let start = (y - area.y0) as usize * width + (x0 - area.x0) as usize;
            coverage[start..start + row.len()].copy_from_slice(row);
        });
        Self { x: area.x0, y: area.y0, width, height, coverage }
    }
}

/// Calculates the coverage of polygons with the non-zero rule and gives it to `sink` as rows:
/// the row number, the first column and the values.
fn rasterize(polygons: &[Vec<Point>], area: Area, mut sink: impl FnMut(i32, i32, &[f32])) {
    if area.is_empty() {
        return;
    }
    struct Edge {
        x: f32,
        slope: f32,
        y0: f32,
        y1: f32,
        winding: i32,
    }
    let height = (area.y1 - area.y0) as usize;
    let mut edges: Vec<Edge> = Vec::new();
    let mut rows: Vec<Vec<u32>> = vec![Vec::new(); height];
    for polygon in polygons {
        for (i, &a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            if a[1] == b[1] {
                continue;
            }
            let (top, bottom, winding) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
            let first = (top[1].floor() as i32).max(area.y0);
            let last = (bottom[1].ceil() as i32).min(area.y1);
            if first >= last {
                continue;
            }
            for y in first..last {
                rows[(y - area.y0) as usize].push(edges.len() as u32);
            }
            edges.push(Edge { x: top[0], slope: (bottom[0] - top[0]) / (bottom[1] - top[1]), y0: top[1], y1: bottom[1], winding });
        }
    }

    let columns = (area.x1 - area.x0) as usize;
    let left = area.x0 as f32;
    // `delta` is the change of the coverage from one column to the next.
    let mut delta = vec![0.0f32; columns + 2];
    let mut coverage = vec![0.0f32; columns];
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    let weight = 1.0 / SUB_LINES as f32;
    for (r, list) in rows.iter().enumerate() {
        if list.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = (columns, 0usize);
        for s in 0..SUB_LINES {
            let y = (area.y0 + r as i32) as f32 + (s as f32 + 0.5) * weight;
            crossings.clear();
            for &e in list {
                let e = &edges[e as usize];
                if y >= e.y0 && y < e.y1 {
                    crossings.push((e.x + (y - e.y0) * e.slope, e.winding));
                }
            }
            crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            let mut start = 0.0;
            for &(x, w) in &crossings {
                if winding == 0 {
                    start = x;
                }
                winding += w;
                if winding == 0 {
                    let (a, b) = ((start - left).clamp(0.0, columns as f32), (x - left).clamp(0.0, columns as f32));
                    if b > a {
                        for (edge, sign) in [(a, weight), (b, -weight)] {
                            let i = edge as usize;
                            let part = edge - i as f32;
                            delta[i] += sign * (1.0 - part);
                            delta[i + 1] += sign * part;
                        }
                        lo = lo.min(a as usize);
                        hi = hi.max((b.ceil() as usize).min(columns));
                    }
                }
            }
        }
        if lo < hi {
            let mut sum = 0.0;
            for i in lo..hi {
                sum += delta[i];
                coverage[i] = sum;
            }
            sink(area.y0 + r as i32, area.x0 + lo as i32, &coverage[lo..hi]);
            delta[lo..(hi + 2).min(columns + 2)].fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(s: &Surface) -> Clip {
        Clip { area: s.area(), rounded: Vec::new() }
    }

    #[test]
    fn a_polygon_covers_exactly_its_area() {
        // A triangle with the area 6.
        let mask = Mask::from_polygons(&[vec![[1.0, 1.0], [5.0, 1.0], [1.0, 4.0]]]);
        let sum: f32 = mask.coverage.iter().sum();
        assert!((sum - 6.0).abs() < 0.01, "{sum}");
        // A box with edges in the middle of a pixel.
        let mask = Mask::from_polygons(&[vec![[0.5, 0.5], [2.5, 0.5], [2.5, 1.0], [0.5, 1.0]]]);
        assert_eq!(&mask.coverage[..3], &[0.25, 0.5, 0.25]);
    }

    #[test]
    fn overlapping_pieces_do_not_add_up() {
        let square = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        let mask = Mask::from_polygons(&[square.clone(), square]);
        assert!(mask.coverage.iter().all(|&c| c <= 1.0 + 1e-5));
        assert!((mask.coverage.iter().sum::<f32>() - 16.0).abs() < 1e-3);
    }

    #[test]
    fn two_textures_with_a_border_look_like_one_picture() {
        let picture = |from: u32, to: u32| {
            let line = (from..to).flat_map(|x| [(x * 37 % 256) as u8, (x * 91 % 256) as u8, 0, 255]);
            PixelData { width: to - from, height: 1, rgba: line.collect() }
        };
        // 40 columns at 150 % are 60 pixels. The edge between the two textures is at column 20, pixel 30.
        let mut one = Surface::new(60, 1, [0.0, 0.0, 0.0, 1.0]);
        let all = open(&one);
        one.draw_image(&picture(0, 40), [0.0, 0.0, 60.0, 1.0], ImageFilter::Linear, &all);
        let difference = |border: u32| {
            let mut two = Surface::new(60, 1, [0.0, 0.0, 0.0, 1.0]);
            for (from, to, x0, x1) in [(0, 20 + border, 0, 30), (20 - border, 40, 30, 60)] {
                let clip = Clip { area: Area { x0, y0: 0, x1, y1: 1 }, rounded: Vec::new() };
                two.draw_image(&picture(from, to), [from as f32 * 1.5, 0.0, to as f32 * 1.5, 1.0], ImageFilter::Linear, &clip);
            }
            (0..60).flat_map(|x| (0..3).map(move |k| (x, k))).map(|(x, k)| one.pixel(x, 0)[k].abs_diff(two.pixel(x, 0)[k])).max()
        };
        assert!(difference(4) <= Some(1), "{:?}", difference(4));
        assert!(difference(0) > Some(10), "without a border the seam is visible");
    }

    #[test]
    fn blending_uses_encoded_values_and_rounds_like_an_eight_bit_surface() {
        // Values from `docs/screenshots/default.png`: the active chip and the green button.
        let mut s = Surface::new(4, 1, [83.0 / 255.0, 83.0 / 255.0, 83.0 / 255.0, 1.0]);
        let clip = open(&s);
        let tint = |r: f32, g: f32, b: f32, a: f32| [r / 255.0, g / 255.0, b / 255.0, a];
        s.fill_box(RoundBox::new(0.0, 0.0, 1.0, 1.0, 0.0), tint(55.0, 142.0, 240.0, 0.28), &clip);
        s.fill_box(RoundBox::new(1.0, 0.0, 2.0, 1.0, 0.0), tint(74.0, 222.0, 128.0, 0.16), &clip);
        assert_eq!(s.pixel(0, 0), [75, 100, 127]);
        assert_eq!(s.pixel(1, 0), [82, 106, 90]);
        assert_eq!(s.pixel(2, 0), [83, 83, 83]);
    }

    #[test]
    fn a_shadow_keeps_the_mass_of_its_box_and_falls_to_half_at_the_edge() {
        let shape = RoundBox::new(60.0, 60.0, 140.0, 120.0, 0.0);
        let (step, n) = (1.0, 200);
        let grid = shadow_grid(&shape, 10.0, [0.5, 0.5], step, n, n);
        let mass: f32 = grid.iter().sum();
        assert!((mass - 80.0 * 60.0).abs() < 5.0, "{mass}");
        // The center of the left edge is far from the corners.
        let edge = (grid[90 * n + 59] + grid[90 * n + 60]) * 0.5;
        assert!((edge - 0.5).abs() < 0.01, "{edge}");
        let rounded = shadow_grid(&RoundBox::new(60.0, 60.0, 140.0, 120.0, 20.0), 10.0, [0.5, 0.5], step, n, n);
        let expected = 80.0 * 60.0 - (4.0 - std::f32::consts::PI) * 400.0;
        assert!((rounded.iter().sum::<f32>() - expected).abs() < 12.0);
    }

    #[test]
    fn a_rounded_clip_removes_the_corners() {
        let mut s = Surface::new(20, 20, [0.0, 0.0, 0.0, 1.0]);
        let clip = Clip { area: s.area(), rounded: vec![RoundBox::new(0.0, 0.0, 20.0, 20.0, 8.0)] };
        s.fill_box(RoundBox::new(0.0, 0.0, 20.0, 20.0, 0.0), [1.0, 1.0, 1.0, 1.0], &clip);
        assert_eq!(s.pixel(0, 0), [0, 0, 0]);
        assert_eq!(s.pixel(10, 0), [255, 255, 255]);
        assert_eq!(s.pixel(10, 10), [255, 255, 255]);
        let covered = s.data.chunks(4).map(|p| p[0] as f32 / 255.0).sum::<f32>();
        let expected = 400.0 - (4.0 - std::f32::consts::PI) * 64.0;
        assert!((covered - expected).abs() < 1.0, "{covered} {expected}");
    }

    #[test]
    fn nearest_and_linear_filters_differ_only_between_texels() {
        let image = PixelData { width: 2, height: 1, rgba: vec![0, 0, 0, 255, 200, 200, 200, 255] };
        let mut s = Surface::new(8, 1, [1.0, 0.0, 0.0, 1.0]);
        let clip = open(&s);
        s.draw_image(&image, [0.0, 0.0, 8.0, 1.0], ImageFilter::Nearest, &clip);
        let row: Vec<u8> = (0..8).map(|x| s.pixel(x, 0)[0]).collect();
        assert_eq!(row, [0, 0, 0, 0, 200, 200, 200, 200]);
        s.draw_image(&image, [0.0, 0.0, 8.0, 1.0], ImageFilter::Linear, &clip);
        let row: Vec<u8> = (0..8).map(|x| s.pixel(x, 0)[0]).collect();
        assert_eq!(row, [0, 0, 25, 75, 125, 175, 200, 200]);
    }
}
