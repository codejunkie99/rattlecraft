//! Draws an image through a triangle mesh.
//!
//! Each vertex has a source position and a destination position. The edge test uses whole
//! numbers and one rule for a pixel center that is exactly on an edge, so two triangles with
//! a common edge draw each pixel exactly once: the mesh has no holes and no seams. Where the
//! mesh lies on itself, the depth gives the order, and transparent parts show the lower part.

use rayon::prelude::*;

use super::apply::Warp;
use super::geom::{IRect, V2};
use super::sampler::{Image, Texture, color, pixel};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub src: V2,
    pub dst: V2,
    /// The weight for a projective map. It is 1 for an affine map.
    pub weight: f64,
    /// A larger value is nearer to the viewer.
    pub depth: f64,
}

impl Vertex {
    pub fn new(src: V2, dst: V2) -> Self {
        Self { src, dst, weight: 1.0, depth: 0.0 }
    }
}

/// One triangle that is ready to draw.
struct Tri {
    /// The corners in units of 1/256 pixel, clockwise on the screen.
    p: [[i64; 2]; 3],
    /// Maps a destination position to the homogeneous source position.
    map: [f64; 9],
    /// Maps a destination position to the depth.
    depth: [f64; 3],
    src: IRect,
    dst: IRect,
}

pub struct Mesh {
    tris: Vec<Tri>,
}

const UNIT: f64 = 256.0;
/// Positions farther away have no effect on a document.
const FAR: f64 = 4_000_000.0;
pub const MAX_TRIANGLES: usize = 4_000_000;

fn edge(a: [i64; 2], b: [i64; 2], x: i64, y: i64) -> i64 {
    (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
}

impl Mesh {
    /// Triangles with an invalid index, without an area or with a position that is too far
    /// away are not drawn.
    pub fn new(vertices: &[Vertex], triangles: &[[u32; 3]]) -> Result<Mesh, String> {
        if triangles.len() > MAX_TRIANGLES {
            return Err("The mesh has too many triangles".into());
        }
        let tris = triangles.par_iter().filter_map(|t| {
            let v = [vertices.get(t[0] as usize)?, vertices.get(t[1] as usize)?, vertices.get(t[2] as usize)?];
            Self::prepare(v)
        });
        Ok(Mesh { tris: tris.collect() })
    }

    fn prepare(mut v: [&Vertex; 3]) -> Option<Tri> {
        let good = |v: &Vertex| {
            v.dst.is_finite() && v.src.is_finite() && v.dst.x.abs() < FAR && v.dst.y.abs() < FAR && v.weight > 0.0 && v.weight.is_finite()
        };
        if !v.iter().all(|v| good(v)) {
            return None;
        }
        let fixed = |v: &Vertex| [(v.dst.x * UNIT).round() as i64, (v.dst.y * UNIT).round() as i64];
        let mut p = v.map(fixed);
        let area = edge(p[0], p[1], p[2][0], p[2][1]);
        if area == 0 {
            return None;
        }
        if area < 0 {
            v.swap(1, 2);
            p.swap(1, 2);
        }
        // The barycentric coordinates are linear functions of the destination position.
        let q = p.map(|p| [p[0] as f64 / UNIT, p[1] as f64 / UNIT]);
        let inv = UNIT * UNIT / area.abs() as f64;
        let bary: [[f64; 3]; 3] = std::array::from_fn(|i| {
            let (a, b) = (q[(i + 1) % 3], q[(i + 2) % 3]);
            [(a[1] - b[1]) * inv, (b[0] - a[0]) * inv, (a[0] * b[1] - b[0] * a[1]) * inv]
        });
        let mut map = [0.0; 9];
        let mut depth = [0.0; 3];
        for (b, v) in bary.iter().zip(v) {
            for k in 0..3 {
                map[k] += b[k] * v.src.x * v.weight;
                map[3 + k] += b[k] * v.src.y * v.weight;
                map[6 + k] += b[k] * v.weight;
                depth[k] += b[k] * v.depth;
            }
        }
        Some(Tri { p, map, depth, src: IRect::around(v.map(|v| v.src)), dst: IRect::around(v.map(|v| v.dst)).expand(1) })
    }

    pub fn len(&self) -> usize {
        self.tris.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }
}

impl Tri {
    /// The source position relative to the texture, and its change for one pixel to the
    /// right and one pixel down.
    #[inline]
    fn sample(&self, x: i32, y: i32, origin: (f64, f64)) -> ([f32; 2], [f32; 2], [f32; 2]) {
        let m = &self.map;
        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
        let w = 1.0 / (m[6] * px + m[7] * py + m[8]);
        let (sx, sy) = ((m[0] * px + m[1] * py + m[2]) * w, (m[3] * px + m[4] * py + m[5]) * w);
        let d = |a: f64, s: f64, k: usize| ((a - s * m[6 + k]) * w) as f32;
        (
            [(sx - origin.0) as f32, (sy - origin.1) as f32],
            [d(m[0], sx, 0), d(m[3], sy, 0)],
            [d(m[1], sx, 1), d(m[4], sy, 1)],
        )
    }
}

const NONE: u32 = u32::MAX;
const BAND: i32 = 16;

impl Warp for Mesh {
    fn bounds(&self, src: &IRect) -> IRect {
        // The filter reads up to two pixels around a position, and more where the image
        // becomes smaller. The margin contains one output pixel in addition.
        let near = src.expand(2);
        self.tris
            .par_iter()
            .filter(|t| !t.src.expand(1).intersect(&near).is_empty())
            .map(|t| t.dst)
            .reduce(|| IRect::EMPTY, |a, b| a.union(&b))
    }

    fn render<T: Texture>(&self, tex: &T, region: IRect) -> Image<T::Px> {
        let mut out: Image<T::Px> = Image::new(region);
        if region.is_empty() {
            return out;
        }
        let w = region.w() as usize;
        let bands = (region.h() as usize).div_ceil(BAND as usize);
        let mut bins: Vec<Vec<u32>> = vec![Vec::new(); bands];
        for (i, t) in self.tris.iter().enumerate() {
            let r = t.dst.intersect(&region);
            if !r.is_empty() {
                for b in (r.y0 - region.y0) / BAND..=(r.y1 - 1 - region.y0) / BAND {
                    bins[b as usize].push(i as u32);
                }
            }
        }
        let origin = (tex.origin().0 as f64 + 0.5, tex.origin().1 as f64 + 0.5);
        out.px.par_chunks_mut(w * BAND as usize).zip(&bins).enumerate().for_each(|(b, (rows, bin))| {
            let y0 = region.y0 + b as i32 * BAND;
            let y1 = (y0 + BAND).min(region.y1);
            let mut first = vec![NONE; rows.len()];
            let mut more: Vec<(u32, u32)> = Vec::new();
            for &i in bin {
                let t = &self.tris[i as usize];
                let r = t.dst.intersect(&IRect::new(region.x0, y0, region.x1, y1));
                // A pixel center on an edge belongs to the triangle only for a top or left edge.
                let bias = |a: [i64; 2], b: [i64; 2]| if b[1] < a[1] || (b[1] == a[1] && b[0] > a[0]) { 0 } else { -1 };
                let e = [(t.p[0], t.p[1]), (t.p[1], t.p[2]), (t.p[2], t.p[0])];
                for y in r.y0..r.y1 {
                    let cy = y as i64 * 256 + 128;
                    let cx = r.x0 as i64 * 256 + 128;
                    let mut v = e.map(|(a, b)| edge(a, b, cx, cy) + bias(a, b));
                    let step = e.map(|(a, b)| (b[1] - a[1]) * 256);
                    let row = (y - y0) as usize * w;
                    let mut entered = false;
                    for x in r.x0..r.x1 {
                        if v[0] >= 0 && v[1] >= 0 && v[2] >= 0 {
                            entered = true;
                            let k = row + (x - region.x0) as usize;
                            if first[k] == NONE {
                                first[k] = i;
                            } else {
                                more.push((k as u32, i));
                            }
                        } else if entered {
                            break;
                        }
                        for (v, s) in v.iter_mut().zip(step) {
                            *v -= s;
                        }
                    }
                }
            }
            more.sort_unstable();
            for (k, px) in rows.iter_mut().enumerate() {
                if first[k] == NONE {
                    continue;
                }
                let (x, y) = (region.x0 + (k % w) as i32, y0 + (k / w) as i32);
                let from = more.partition_point(|m| m.0 < k as u32);
                let count = more[from..].iter().take_while(|m| m.0 == k as u32).count();
                if count == 0 {
                    let (p, jx, jy) = self.tris[first[k] as usize].sample(x, y, origin);
                    *px = pixel(tex, p, jx, jy);
                    continue;
                }
                let mut stack: Vec<(f64, u32)> = std::iter::once(first[k])
                    .chain(more[from..from + count].iter().map(|m| m.1))
                    .map(|i| {
                        let d = &self.tris[i as usize].depth;
                        (d[0] * (x as f64 + 0.5) + d[1] * (y as f64 + 0.5) + d[2], i)
                    })
                    .collect();
                // The nearest part first. At the same depth the later triangle is nearer.
                stack.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
                let mut sum = [0.0f32; 4];
                for (_, i) in stack {
                    let (p, jx, jy) = self.tris[i as usize].sample(x, y, origin);
                    let c = color(tex, p, jx, jy);
                    let free = 1.0 - (sum[3] / 255.0).clamp(0.0, 1.0);
                    for k in 0..4 {
                        sum[k] += c[k].max(if k == 3 { 0.0 } else { f32::MIN }) * free;
                    }
                    if sum[3] >= 254.99 {
                        break;
                    }
                }
                *px = tex.encode(sum);
            }
        });
        out
    }
}

/// A regular grid of vertices as triangles. The grid has `nx` columns and `ny` rows.
pub fn grid_triangles(nx: usize, ny: usize) -> Vec<[u32; 3]> {
    let mut out = Vec::with_capacity(nx.saturating_sub(1) * ny.saturating_sub(1) * 2);
    for j in 1..ny {
        for i in 1..nx {
            let (a, b) = (((j - 1) * nx + i - 1) as u32, ((j - 1) * nx + i) as u32);
            let (c, d) = ((j * nx + i) as u32, (j * nx + i - 1) as u32);
            // Each second cell uses the other diagonal, so the grid has no direction.
            if (i + j) % 2 == 0 {
                out.extend([[a, b, c], [a, c, d]]);
            } else {
                out.extend([[a, b, d], [b, c, d]]);
            }
        }
    }
    out
}

/// Adds one ring of cells around a grid. It continues the map in a straight line, at least
/// three pixels in the source and in the destination. The image is transparent there, and
/// so the filter gives its edge the correct coverage.
pub fn with_border(v: &[Vertex], nx: usize, ny: usize) -> (Vec<Vertex>, usize, usize) {
    let beyond = |a: &Vertex, inner: &Vertex| {
        let (s, d) = (a.src - inner.src, a.dst - inner.dst);
        let need = |l: f64| if l > 1e-9 { 3.0 / l } else { 0.0 };
        let k = need(s.len()).max(need(d.len())).clamp(0.01, 256.0);
        Vertex { src: a.src + s * k, dst: a.dst + d * k, ..*a }
    };
    let (mx, my) = (nx + 2, ny + 2);
    let mut out = vec![v[0]; mx * my];
    for j in 0..ny {
        for i in 0..nx {
            out[(j + 1) * mx + i + 1] = v[j * nx + i];
        }
    }
    for j in 1..=ny {
        out[j * mx] = beyond(&out[j * mx + 1], &out[j * mx + 2]);
        out[j * mx + mx - 1] = beyond(&out[j * mx + mx - 2], &out[j * mx + mx - 3]);
    }
    for i in 0..mx {
        out[i] = beyond(&out[mx + i], &out[2 * mx + i]);
        out[(my - 1) * mx + i] = beyond(&out[(my - 2) * mx + i], &out[(my - 3) * mx + i]);
    }
    (out, mx, my)
}

#[cfg(test)]
mod tests {
    use super::super::geom::v2;
    use super::super::sampler::{Edge, Rgba8Texture};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    fn grid(w: f64, h: f64, n: usize, f: impl Fn(V2) -> V2) -> Vec<Vertex> {
        let at = |i: usize, s: f64| s * i as f64 / (n - 1) as f64;
        (0..n * n).map(|k| v2(at(k % n, w), at(k / n, h))).map(|p| Vertex::new(p, f(p))).collect()
    }

    fn picture() -> Surface {
        let mut s = Surface::blank(60, 40);
        for y in 0..40 {
            for x in 0..60 {
                s.set_pixel(x, y, Rgba8::new((x * 4) as u8, (y * 6) as u8, (x * y) as u8, 255));
            }
        }
        s
    }

    #[test]
    fn a_mesh_without_a_change_gives_identical_pixels() {
        let s = picture();
        let tex = Rgba8Texture::new(&s, 5, -3, Edge::Transparent);
        let v = grid(60.0, 40.0, 9, |p| p);
        let v: Vec<Vertex> = v.iter().map(|v| Vertex::new(v.src + v2(5.0, -3.0), v.dst + v2(5.0, -3.0))).collect();
        let m = Mesh::new(&v, &grid_triangles(9, 9)).unwrap();
        assert_eq!(m.render(&tex, IRect::from_size(5, -3, 60, 40)).px.as_flattened(), &s.data[..]);
        assert!(m.render(&tex, IRect::new(-20, -20, 0, 0)).px.iter().all(|p| *p == [0; 4]));
        assert!(m.bounds(&IRect::from_size(5, -3, 60, 40)).contains_rect(&IRect::from_size(5, -3, 60, 40)));
    }

    #[test]
    fn a_deformed_mesh_has_no_holes_and_no_seams() {
        // An opaque image with one color shows each hole and each double pixel.
        let s = Surface::new(200, 200, Rgba8::new(90, 160, 30, 255));
        let tex = Rgba8Texture::new(&s, 0, 0, Edge::Clamp);
        let v = grid(200.0, 200.0, 24, |p| v2(p.x * 1.37 + 9.0 * (p.y / 17.0).sin(), p.y * 0.83 + 7.0 * (p.x / 13.0).cos() + 20.3));
        let m = Mesh::new(&v, &grid_triangles(24, 24)).unwrap();
        let out = m.render(&tex, IRect::new(-20, -20, 300, 220));
        // The mesh covers at least the rows 27.3 to 179.3 and the columns 9 to 265.
        for y in 28..179 {
            for x in 9..264 {
                assert_eq!(out.get(x, y), [90, 160, 30, 255], "{x} {y}");
            }
        }
        // Each pixel center belongs to exactly one triangle: the area is the number of pixels.
        let count = out.px.iter().filter(|p| p[3] == 255).count() as f64;
        assert!((count - 200.0 * 1.37 * 200.0 * 0.83).abs() < 700.0, "{count}");
    }

    #[test]
    fn the_depth_gives_the_order_and_transparent_parts_show_the_lower_part() {
        let mut s = Surface::new(20, 10, Rgba8::new(255, 0, 0, 255));
        for y in 0..10 {
            for x in 10..20 {
                s.set_pixel(x, y, Rgba8::new(0, 0, 255, if y < 5 { 255 } else { 0 }));
            }
        }
        let tex = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        // Two quads, the left half and the right half of the image, at the same place.
        let quad = |x: f64, depth: f64| {
            [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(0.0, 10.0)].map(|p| Vertex { depth, ..Vertex::new(p + v2(x, 0.0), p) })
        };
        for (right, want) in [(1.0, [0, 0, 255, 255]), (-1.0, [255, 0, 0, 255])] {
            let v: Vec<Vertex> = quad(0.0, 0.0).into_iter().chain(quad(10.0, right)).collect();
            let m = Mesh::new(&v, &[[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]]).unwrap();
            let out = m.render(&tex, IRect::new(0, 0, 10, 10));
            assert_eq!(out.get(4, 2), want);
            assert_eq!(out.get(4, 8), [255, 0, 0, 255], "the lower part shows through");
        }
    }

    #[test]
    fn invalid_triangles_are_ignored() {
        let p = |x: f64, y: f64| Vertex::new(v2(x, y), v2(x, y));
        let v = [p(0.0, 0.0), p(4.0, 0.0), p(f64::NAN, 4.0), p(1e12, 1.0), p(8.0, 0.0), Vertex { weight: 0.0, ..p(1.0, 5.0) }];
        let m = Mesh::new(&v, &[[0, 1, 2], [0, 1, 3], [0, 1, 4], [0, 1, 9], [0, 1, 5]]).unwrap();
        assert!(m.is_empty());
        assert_eq!(m.bounds(&IRect::new(0, 0, 9, 9)), IRect::EMPTY);
    }
}
