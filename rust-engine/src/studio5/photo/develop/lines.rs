//! Straight lines in an image and the camera rotation that makes them vertical or horizontal.

use crate::studio5::photo::develop::params::Upright;
use crate::studio5::photo::linalg::{Mat3, Normal, Rng, levenberg_marquardt, symmetric_eigen};
use crate::studio5::photo::plane::{Plane, gaussian, shrink};

/// A line segment with its two end points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub a: (f64, f64),
    pub b: (f64, f64),
}

impl Segment {
    pub fn length(&self) -> f64 {
        (self.b.0 - self.a.0).hypot(self.b.1 - self.a.1)
    }

    fn vertical(&self) -> bool {
        (self.b.1 - self.a.1).abs() > (self.b.0 - self.a.0).abs()
    }
}

/// Weakest gradient of a line, for encoded values 0..1 per pixel.
const MIN_GRADIENT: f32 = 0.012;
const MAX_SEGMENTS: usize = 2000;

/// Finds line segments. Regions of pixels with the same gradient direction grow from the
/// strongest edges, and each region becomes one segment. The positions are pixels of `luma`.
pub fn detect(luma: &Plane, max_side: usize) -> Vec<Segment> {
    let f = luma.w.max(luma.h).div_ceil(max_side.max(64)).max(1);
    let img = gaussian(&shrink(luma, f), 0.7);
    let (w, h) = (img.w, img.h);
    if w < 8 || h < 8 {
        return Vec::new();
    }
    let mut mag = vec![0.0f32; w * h];
    let mut dir = vec![(0.0f32, 0.0f32); w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let at = |dx: usize, dy: usize| img.at(x + dx - 1, y + dy - 1);
            // The Scharr kernel has the smallest error of the direction in a 3x3 window.
            let gx = (3.0 * (at(2, 0) - at(0, 0)) + 10.0 * (at(2, 1) - at(0, 1)) + 3.0 * (at(2, 2) - at(0, 2))) / 32.0;
            let gy = (3.0 * (at(0, 2) - at(0, 0)) + 10.0 * (at(1, 2) - at(1, 0)) + 3.0 * (at(2, 2) - at(2, 0))) / 32.0;
            let m = (gx * gx + gy * gy).sqrt();
            let i = y * w + x;
            mag[i] = m;
            dir[i] = if m > 0.0 { (gx / m, gy / m) } else { (0.0, 0.0) };
        }
    }
    let mut seeds: Vec<u32> = (0..mag.len() as u32).filter(|&i| mag[i as usize] >= MIN_GRADIENT).collect();
    // A fixed order for equal gradients gives the same lines in each run.
    seeds.sort_unstable_by(|&a, &b| mag[b as usize].total_cmp(&mag[a as usize]).then(a.cmp(&b)));
    let shortest = ((w * w + h * h) as f64).sqrt() * 0.03;
    let mut used = vec![false; w * h];
    let mut region: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for s in seeds {
        if used[s as usize] || out.len() >= MAX_SEGMENTS {
            continue;
        }
        grow(s, 0.924, w, &mag, &dir, &mut used, &mut region);
        let mut fit = fit_region(&region, w, &mag);
        if fit.is_some_and(|(s, density)| density < 0.6 && s.length() >= shortest) {
            // A bent region is not a line. A smaller angle limit separates its straight parts.
            region.iter().for_each(|&i| used[i as usize] = false);
            grow(s, 0.98, w, &mag, &dir, &mut used, &mut region);
            fit = fit_region(&region, w, &mag);
        }
        if let Some((s, density)) = fit
            && density >= 0.6
            && s.length() >= shortest
        {
            let k = f as f64;
            let full = |p: (f64, f64)| ((p.0 + 0.5) * k - 0.5, (p.1 + 0.5) * k - 0.5);
            out.push(Segment { a: full(s.a), b: full(s.b) });
        }
    }
    out
}

/// Collects the connected pixels with a gradient direction close to the mean of the region.
fn grow(seed: u32, min_cos: f32, w: usize, mag: &[f32], dir: &[(f32, f32)], used: &mut [bool], region: &mut Vec<u32>) {
    region.clear();
    region.push(seed);
    used[seed as usize] = true;
    let mut sum = dir[seed as usize];
    let mut next = 0;
    while next < region.len() {
        let i = region[next] as usize;
        next += 1;
        let l = (sum.0 * sum.0 + sum.1 * sum.1).sqrt().max(1e-9);
        // The border pixels have no gradient, so the neighbors are always inside of the image.
        for d in [i - w - 1, i - w, i - w + 1, i - 1, i + 1, i + w - 1, i + w, i + w + 1] {
            if !used[d] && mag[d] >= MIN_GRADIENT && (dir[d].0 * sum.0 + dir[d].1 * sum.1) / l >= min_cos {
                used[d] = true;
                sum = (sum.0 + dir[d].0, sum.1 + dir[d].1);
                region.push(d as u32);
            }
        }
    }
}

/// The main axis of a region, and the part of its rectangle that the region fills.
fn fit_region(region: &[u32], w: usize, mag: &[f32]) -> Option<(Segment, f64)> {
    if region.len() < 12 {
        return None;
    }
    let at = |i: u32| ((i as usize % w) as f64, (i as usize / w) as f64, mag[i as usize] as f64);
    let (mut m, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for &i in region {
        let (x, y, g) = at(i);
        m += g;
        cx += g * x;
        cy += g * y;
    }
    let (cx, cy) = (cx / m, cy / m);
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for &i in region {
        let (x, y, g) = at(i);
        xx += g * (x - cx).powi(2);
        xy += g * (x - cx) * (y - cy);
        yy += g * (y - cy).powi(2);
    }
    let a = 0.5 * (2.0 * xy).atan2(xx - yy);
    let (s, c) = a.sin_cos();
    let (mut lo, mut hi, mut wide) = (f64::MAX, f64::MIN, 0.0f64);
    for &i in region {
        let (x, y, _) = at(i);
        let t = (x - cx) * c + (y - cy) * s;
        lo = lo.min(t);
        hi = hi.max(t);
        wide = wide.max(((y - cy) * c - (x - cx) * s).abs());
    }
    let density = region.len() as f64 / ((hi - lo + 1.0) * (2.0 * wide + 1.0));
    Some((Segment { a: (cx + lo * c, cy + lo * s), b: (cx + hi * c, cy + hi * s) }, density))
}

/// A segment as the plane through the camera and the line. `n` is the normal of the plane and
/// `mid` is the direction to the middle of the segment.
struct Ray {
    n: [f64; 3],
    mid: [f64; 3],
    weight: f64,
    vertical: bool,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let l = dot(v, v).sqrt();
    (l > 1e-12).then(|| v.map(|x| x / l))
}

fn rays(segments: &[Segment], focal: f64) -> Vec<Ray> {
    segments
        .iter()
        .filter_map(|s| {
            let ray = |p: (f64, f64)| [p.0 / focal, p.1 / focal, 1.0];
            let n = unit(cross(ray(s.a), ray(s.b)))?;
            let mid = unit(ray(((s.a.0 + s.b.0) / 2.0, (s.a.1 + s.b.1) / 2.0)))?;
            Some(Ray { n, mid, weight: s.length(), vertical: s.vertical() })
        })
        .collect()
}

/// The sine of the angle between a segment and the line from its middle to the vanishing point
/// of the direction `d`.
fn error(r: &Ray, d: [f64; 3]) -> f64 {
    let c = dot(r.mid, d);
    dot(r.n, d).abs() / (1.0 - c * c).max(1e-6).sqrt()
}

/// Largest angle between a line and its vanishing point, as a sine (2 degrees).
const TOLERANCE: f64 = 0.035;

fn score(rays: &[&Ray], d: [f64; 3]) -> f64 {
    rays.iter().map(|r| r.weight * (1.0 - (error(r, d) / TOLERANCE).powi(2)).max(0.0)).sum()
}

/// The direction in space that most of the lines have. `axis` is the expected direction.
fn vanishing_direction(rays: &[&Ray], axis: [f64; 3], max_angle: f64) -> Option<([f64; 3], f64)> {
    if rays.len() < 2 {
        return None;
    }
    let turn = |d: [f64; 3]| if dot(d, axis) < 0.0 { d.map(|v| -v) } else { d };
    let limit = max_angle.cos();
    let mut best = (axis, score(rays, axis));
    let mut rng = Rng::new(0x5eed);
    let total = rays.len() * (rays.len() - 1) / 2;
    for t in 0..total.min(3000) {
        let (i, j) = if total <= 3000 {
            // Few lines: test each pair one time.
            let i = ((1.0 + 8.0 * t as f64).sqrt() * 0.5 + 0.5) as usize;
            (i, t - i * (i - 1) / 2)
        } else {
            (rng.below(rays.len()), rng.below(rays.len()))
        };
        let Some(d) = (i != j).then(|| unit(cross(rays[i].n, rays[j].n))).flatten().map(turn) else { continue };
        if dot(d, axis) >= limit {
            let s = score(rays, d);
            if s > best.1 {
                best = (d, s);
            }
        }
    }
    for _ in 0..5 {
        // The direction with the smallest sum of squares is the smallest eigenvector.
        let mut m = vec![0.0; 9];
        let mut count = 0;
        for r in rays {
            let e = error(r, best.0) / TOLERANCE;
            if e < 1.0 {
                count += 1;
                let w = r.weight * (1.0 - e * e).powi(2) / (1.0 - dot(r.mid, best.0).powi(2)).max(1e-3);
                for a in 0..3 {
                    for b in 0..3 {
                        m[a * 3 + b] += w * r.n[a] * r.n[b];
                    }
                }
            }
        }
        if count < 2 {
            break;
        }
        let v = &symmetric_eigen(m, 3)[0].1;
        let d = turn([v[0], v[1], v[2]]);
        let s = score(rays, d);
        if dot(d, axis) < limit || s < best.1 {
            break;
        }
        best = (d, s);
    }
    let count = rays.iter().filter(|r| error(r, best.0) < TOLERANCE).count();
    (count >= 2 && best.1 > 0.15).then_some(best)
}

/// What the upright function found.
#[derive(Clone, Copy, Debug)]
pub struct UprightResult {
    /// Rotation of the camera from the image to the corrected image.
    pub rotation: Mat3,
    /// Number of lines that the image contains.
    pub lines: usize,
}

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];

/// Finds the rotation for a mode. The segments are relative to the image center, with the half
/// diagonal as the unit. `focal` has the same unit. `None` means that the lines give no answer.
pub fn upright(mode: Upright, segments: &[Segment], focal: f64) -> Option<UprightResult> {
    let all = rays(segments, focal);
    let result = |rotation: Mat3| Some(UprightResult { rotation, lines: segments.len() });
    if mode == Upright::Guided {
        return result(guided(&all, focal, segments)?);
    }
    let near = |r: &&Ray, d: [f64; 3], sine: f64| error(r, d) < sine;
    let upright: Vec<&Ray> = all.iter().filter(|r| r.vertical && near(r, Y, 0.6)).collect();
    let across: Vec<&Ray> = all.iter().filter(|r| !r.vertical && near(r, X, 0.6)).collect();
    let g = vanishing_direction(&upright, Y, 0.8).map(|v| v.0);
    if mode == Upright::Level {
        let angle = match g {
            Some(g) => g[0].atan2(g[1]),
            None => -level_angle(&across)?,
        };
        return result(Mat3::rotation([0.0, 0.0, angle]));
    }
    // Without vertical lines, the horizontal lines can still level the image.
    let Some(g) = g else {
        return result(Mat3::rotation([0.0, 0.0, -level_angle(&across)?]));
    };
    // This axis has no part around the vertical direction, so the view does not turn sideways.
    let sine = g[2].hypot(g[0]);
    let k = if sine > 1e-9 { sine.atan2(g[1]) / sine } else { 1.0 };
    let vertical = Mat3::rotation([-g[2] * k, 0.0, g[0] * k]);
    if mode == Upright::Vertical {
        return result(vertical);
    }
    let h = horizontal_direction(&across, g);
    let full = h.map(|h| {
        let z = cross(h, g);
        Mat3([h[0], h[1], h[2], g[0], g[1], g[2], z[0], z[1], z[2]])
    });
    if mode == Upright::Full {
        return result(full.unwrap_or(vertical));
    }
    // The automatic mode levels the image completely. It corrects the perspective only in part,
    // because a complete correction of a strong perspective looks unnatural.
    let v = vertical.rotation_vector();
    let mut part = Mat3::rotation([v[0] * 0.8, 0.0, v[2]]);
    if let Some(f) = full {
        let yaw = f.mul(&vertical.transpose()).rotation_vector()[1];
        if yaw.abs() < 0.35 {
            part = Mat3::rotation([0.0, yaw * 0.5, 0.0]).mul(&part);
        }
    }
    result(part)
}

/// The typical angle of lines that are almost horizontal, in radians.
fn level_angle(across: &[&Ray]) -> Option<f64> {
    let angle = |r: &Ray| -(r.n[0] / r.n[1]).atan();
    let mut v: Vec<(f64, f64)> = across.iter().filter(|r| r.n[1].abs() > 0.5).map(|r| (angle(r), r.weight)).filter(|a| a.0.abs() < 0.26).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = v.iter().map(|a| a.1).sum();
    if v.len() < 2 || total < 0.3 {
        return None;
    }
    let mut sum = 0.0;
    let mut a = v
        .iter()
        .find(|a| {
            sum += a.1;
            sum >= total / 2.0
        })?
        .0;
    for _ in 0..5 {
        let w = |x: &(f64, f64)| x.1 * (1.0 - ((x.0 - a) / 0.03).powi(2)).max(0.0);
        let s: f64 = v.iter().map(w).sum();
        if s <= 0.0 {
            break;
        }
        a = v.iter().map(|x| w(x) * x.0).sum::<f64>() / s;
    }
    Some(a)
}

/// The main horizontal direction at a right angle to `g`.
fn horizontal_direction(across: &[&Ray], g: [f64; 3]) -> Option<[f64; 3]> {
    let turn = |d: [f64; 3]| if d[0] < 0.0 { d.map(|v| -v) } else { d };
    let mut best: Option<([f64; 3], f64)> = None;
    for r in across {
        let Some(h) = unit(cross(r.n, g)).map(turn) else { continue };
        if h[0] < 0.7 {
            continue;
        }
        let s = score(across, h);
        if best.is_none_or(|b| s > b.1) {
            best = Some((h, s));
        }
    }
    let (mut h, s) = best?;
    if s < 0.3 || across.iter().filter(|r| error(r, h) < TOLERANCE).count() < 2 {
        return None;
    }
    for _ in 0..5 {
        // Turn around g: h(t) = h + t * side, for small t.
        let side = cross(g, h);
        let (mut a, mut b) = (0.0, 0.0);
        for r in across {
            let e = error(r, h) / TOLERANCE;
            if e < 1.0 {
                let w = r.weight * (1.0 - e * e).powi(2);
                a += w * dot(r.n, side).powi(2);
                b += w * dot(r.n, side) * dot(r.n, h);
            }
        }
        if a < 1e-12 {
            break;
        }
        let t = -b / a;
        h = unit(std::array::from_fn(|i| h[i] + t * side[i]))?;
    }
    (h[0] >= 0.7).then_some(h)
}

/// The rotation that makes the lines of the user exactly vertical or horizontal.
fn guided(rays: &[Ray], focal: f64, segments: &[Segment]) -> Option<Mat3> {
    let first = rays.first()?;
    if rays.len() == 1 {
        // One line gives only the rotation of the image.
        let s = segments.first()?;
        let (dx, dy) = (s.b.0 - s.a.0, s.b.1 - s.a.1);
        let a = if first.vertical { (dx / dy).atan() } else { -(dy / dx).atan() };
        return Some(Mat3::rotation([0.0, 0.0, a]));
    }
    let eval = |v: &[f64]| {
        if v.iter().any(|a| a.abs() > 1.3) {
            return None;
        }
        let residuals = |v: &[f64]| -> Vec<f64> {
            let m = Mat3::rotation([v[0], v[1], v[2]]).transpose();
            rays.iter().map(|r| dot(r.n, m.vec(if r.vertical { Y } else { X }))).collect()
        };
        let base = residuals(v);
        let mut n = Normal::new(3);
        let steps: Vec<Vec<f64>> = (0..3)
            .map(|k| {
                let mut u = v.to_vec();
                u[k] += 1e-6;
                residuals(&u)
            })
            .collect();
        for (i, r) in base.iter().enumerate() {
            let j: Vec<f64> = steps.iter().map(|s| (s[i] - r) / 1e-6).collect();
            n.add(&[0, 1, 2], &j, *r, 1.0);
            n.cost += r * r;
        }
        // A small weight for the angles selects the smallest rotation when the lines leave a
        // free direction.
        for (k, a) in v.iter().enumerate() {
            n.add(&[k], &[1.0], *a, 1e-7);
            n.cost += 1e-7 * a * a;
        }
        Some(n)
    };
    let _ = focal;
    let (v, _) = levenberg_marquardt(vec![0.0; 3], 60, eval)?;
    Some(Mat3::rotation([v[0], v[1], v[2]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of a wall with windows, seen by a camera with the rotation `r`.
    fn wall(r: &Mat3, focal: f64) -> Vec<Segment> {
        let mut v = Vec::new();
        let see = |x: f64, y: f64| {
            let p = r.vec([x, y, 3.0]);
            (p[0] / p[2] * focal, p[1] / p[2] * focal)
        };
        for i in -3..=3 {
            let c = i as f64 * 0.4;
            v.push(Segment { a: see(c, -1.0), b: see(c, 1.0) });
            v.push(Segment { a: see(-1.2, c * 0.8), b: see(1.2, c * 0.8) });
        }
        v
    }

    fn degrees(m: &Mat3) -> [f64; 3] {
        m.rotation_vector().map(f64::to_degrees)
    }

    #[test]
    fn the_detector_finds_the_edges_of_a_rectangle() {
        let (s, c) = 0.1f32.sin_cos();
        let p = Plane::from_fn(300, 200, |x, y| {
            let (dx, dy) = (x as f32 - 150.0, y as f32 - 100.0);
            let (u, v) = (dx * c + dy * s, dy * c - dx * s);
            let e = |d: f32| (d + 0.5).clamp(0.0, 1.0);
            0.2 + 0.6 * e(90.0 - u.abs()) * e(50.0 - v.abs())
        });
        let found = detect(&p, 1024);
        assert!(found.len() >= 4, "{found:?}");
        let long = found.iter().filter(|s| s.length() > 150.0).count();
        assert_eq!(long, 2, "{found:?}");
        for s in found.iter().filter(|s| s.length() > 80.0) {
            let a = (s.b.1 - s.a.1).atan2(s.b.0 - s.a.0).to_degrees().rem_euclid(90.0);
            assert!((a - 5.73).abs() < 0.3, "{a}");
        }
        // The same lines at a reduced size.
        assert_eq!(detect(&p, 150).iter().filter(|s| s.length() > 150.0).count(), 2);
        assert!(detect(&Plane::new(100, 100, 0.4), 1024).is_empty() && detect(&Plane::new(3, 3, 0.4), 1024).is_empty());
    }

    #[test]
    fn upright_finds_the_camera_rotation() {
        let f = 1.3;
        let camera = Mat3::rotation([0.0, 0.0, 0.05]).mul(&Mat3::rotation([0.2, 0.0, 0.0])).mul(&Mat3::rotation([0.0, 0.15, 0.0]));
        let seg = wall(&camera, f);
        let full = upright(Upright::Full, &seg, f).unwrap().rotation;
        let rest = degrees(&full.mul(&camera));
        assert!(rest.iter().all(|a| a.abs() < 0.05), "{rest:?}");
        // The vertical mode removes the pitch and the roll, but not the yaw.
        let v = upright(Upright::Vertical, &seg, f).unwrap().rotation;
        let down = v.mul(&camera).vec(Y);
        assert!((down[1] - 1.0).abs() < 1e-5, "{down:?}");
        let auto = upright(Upright::Auto, &seg, f).unwrap().rotation;
        let down = auto.mul(&camera).vec(Y);
        assert!(down[0].abs() < 0.01 && down[2].abs() < 0.06, "{down:?}");
    }

    #[test]
    fn level_removes_the_roll_only() {
        let camera = Mat3::rotation([0.0, 0.0, 0.06]);
        let r = degrees(&upright(Upright::Level, &wall(&camera, 1.3), 1.3).unwrap().rotation);
        assert!((r[2] + 0.06f64.to_degrees()).abs() < 0.02 && r[0] == 0.0 && r[1] == 0.0, "{r:?}");
        // Horizontal lines are sufficient.
        let across: Vec<Segment> = wall(&camera, 1.3).into_iter().filter(|s| !s.vertical()).collect();
        let r = degrees(&upright(Upright::Level, &across, 1.3).unwrap().rotation);
        assert!((r[2] + 0.06f64.to_degrees()).abs() < 0.02, "{r:?}");
        assert!(upright(Upright::Auto, &[], 1.3).is_none());
    }

    #[test]
    fn outliers_do_not_change_the_result() {
        let camera = Mat3::rotation([-0.15, 0.0, 0.0]);
        let mut seg = wall(&camera, 1.3);
        let mut r = Rng::new(3);
        for _ in 0..6 {
            let a = (r.unit() - 0.5, r.unit() - 0.5);
            seg.push(Segment { a, b: (a.0 + r.unit() * 0.4 - 0.2, a.1 + r.unit() * 0.4 - 0.2) });
        }
        let v = upright(Upright::Vertical, &seg, 1.3).unwrap().rotation;
        let down = v.mul(&camera).vec(Y);
        assert!((down[1] - 1.0).abs() < 1e-4, "{down:?}");
    }

    #[test]
    fn guided_lines_become_exact() {
        let f = 1.3;
        let camera = Mat3::rotation([0.12, -0.2, 0.04]);
        let seg = wall(&camera, f);
        // Two vertical and two horizontal lines.
        let pick = [seg[0], seg[12], seg[1], seg[13]];
        let r = upright(Upright::Guided, &pick, f).unwrap().rotation;
        let rest = degrees(&r.mul(&camera));
        assert!(rest.iter().all(|a| a.abs() < 0.05), "{rest:?}");
        // One line turns the image.
        let one = [Segment { a: (0.0, 0.0), b: (0.5, 0.05) }];
        let r = degrees(&upright(Upright::Guided, &one, f).unwrap().rotation);
        assert!((r[2] + 0.1f64.atan().to_degrees()).abs() < 1e-6, "{r:?}");
    }
}
