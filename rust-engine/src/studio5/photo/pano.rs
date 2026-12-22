//! Panorama: groups of images that belong together, camera angles, projections and blending.

use rayon::prelude::*;

use super::align::{Feature, Model, Pair, features, fit, matches, ransac};
use super::blend::{Placed, compensate, multiband, seams};
use super::develop::Frame;
use super::linalg::{Mat3, Normal, levenberg_marquardt, symmetric_eigen};
use super::plane::{Plane, shrink};
use super::warp::warp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Auto,
    Perspective,
    Cylindrical,
    Spherical,
    /// Turns, moves and scales each image.
    Collage,
    /// Only moves each image.
    Reposition,
}

/// Two images that show the same scene.
pub struct Edge {
    pub i: usize,
    pub j: usize,
    /// From pixels of image `i` to pixels of image `j`.
    pub m: Mat3,
    pub pairs: Vec<Pair>,
}

/// Finds all pairs of images with the same content. The order of the images does not matter.
pub fn find_edges(lum: &[Plane], model: Model) -> Vec<Edge> {
    let found: Vec<(Vec<Feature>, f64)> = lum
        .iter()
        .map(|p| {
            let f = p.w.max(p.h).div_ceil(1000).max(1);
            let mut v = features(&shrink(p, f));
            let k = f as f64;
            for p in &mut v {
                (p.x, p.y) = ((p.x + 0.5) * k - 0.5, (p.y + 0.5) * k - 0.5);
            }
            (v, k)
        })
        .collect();
    let mut out = Vec::new();
    for i in 0..lum.len() {
        for j in i + 1..lum.len() {
            let ((a, ka), (b, kb)) = (&found[i], &found[j]);
            let pairs: Vec<Pair> = matches(a, b, 0.8).iter().map(|&(p, q)| [a[p].x, a[p].y, b[q].x, b[q].y]).collect();
            let limit = 3.0 * ka.max(*kb);
            let Some((m, inside)) = ransac(model, &pairs, limit) else { continue };
            // Brown and Lowe: random matches agree less often than this limit.
            let overlap = pairs
                .iter()
                .filter(|q| m.map(q[0], q[1]).is_some_and(|(x, y)| x > -1.0 && y > -1.0 && x < lum[j].w as f64 && y < lum[j].h as f64))
                .count();
            if inside.len() as f64 > 8.0 + 0.3 * overlap as f64 {
                out.push(Edge { i, j, m, pairs: inside.iter().map(|&k| pairs[k]).collect() });
            }
        }
    }
    out
}

/// The largest group of connected images, in the order of the input.
pub fn largest_group(n: usize, edges: &[Edge]) -> Vec<usize> {
    let mut root: Vec<usize> = (0..n).collect();
    fn find(r: &mut [usize], mut i: usize) -> usize {
        while r[i] != i {
            r[i] = r[r[i]];
            i = r[i];
        }
        i
    }
    for e in edges {
        let (a, b) = (find(&mut root, e.i), find(&mut root, e.j));
        root[a.max(b)] = a.min(b);
    }
    let r: Vec<usize> = (0..n).map(|i| find(&mut root, i)).collect();
    let size = |k: usize| r.iter().filter(|v| **v == k).count();
    let top = (0..n).max_by_key(|&k| (size(k), n - k)).unwrap_or(0);
    (0..n).filter(|&i| r[i] == top).collect()
}

/// The strongest connections from one image to all others: pairs of parent and child.
fn spanning_tree(group: &[usize], edges: &[Edge], first: Option<usize>) -> (usize, Vec<(usize, usize)>) {
    let weight = |k: usize| edges.iter().filter(|e| e.i == k || e.j == k).map(|e| e.pairs.len()).sum::<usize>();
    // The start has the shortest way to the most distant image, so errors add up less.
    let depth = |s: usize| {
        let mut seen = vec![s];
        let mut d = 0;
        loop {
            let next: Vec<usize> = group
                .iter()
                .copied()
                .filter(|k| !seen.contains(k) && edges.iter().any(|e| (e.i == *k && seen.contains(&e.j)) || (e.j == *k && seen.contains(&e.i))))
                .collect();
            if next.is_empty() {
                return d;
            }
            seen.extend(next);
            d += 1;
        }
    };
    let start = first.or_else(|| group.iter().copied().min_by_key(|&k| (depth(k), std::cmp::Reverse(weight(k)), k))).unwrap_or(0);
    let mut seen = vec![start];
    let mut tree = Vec::new();
    while seen.len() < group.len() {
        let best = edges.iter().filter(|e| seen.contains(&e.i) != seen.contains(&e.j)).max_by_key(|e| (e.pairs.len(), usize::MAX - e.i * 1000 - e.j));
        let Some(e) = best else { break };
        let (p, c) = if seen.contains(&e.i) { (e.i, e.j) } else { (e.j, e.i) };
        tree.push((p, c));
        seen.push(c);
    }
    (start, tree)
}

fn edge_map(edges: &[Edge], from: usize, to: usize) -> Option<Mat3> {
    edges.iter().find_map(|e| {
        if (e.i, e.j) == (from, to) {
            Some(e.m)
        } else if (e.j, e.i) == (from, to) {
            e.m.inverse()
        } else {
            None
        }
    })
}

/// Transforms from the pixels of each image to one common plane.
pub fn planar_transforms(group: &[usize], edges: &[Edge], model: Model, first: Option<usize>) -> (usize, Vec<(usize, Mat3)>) {
    let (start, tree) = spanning_tree(group, edges, first);
    let mut t: Vec<(usize, Mat3)> = vec![(start, Mat3::IDENTITY)];
    for (p, c) in &tree {
        let parent = t.iter().find(|x| x.0 == *p).map_or(Mat3::IDENTITY, |x| x.1);
        let m = edge_map(edges, *c, *p).unwrap_or(Mat3::IDENTITY);
        t.push((*c, parent.mul(&m).normalized()));
    }
    // Each image moves to the best place between all its neighbors.
    for _ in 0..30 {
        for k in 1..t.len() {
            let id = t[k].0;
            let mut p: Vec<Pair> = Vec::new();
            for e in edges.iter().filter(|e| e.i == id || e.j == id) {
                let other = if e.i == id { e.j } else { e.i };
                let Some(o) = t.iter().find(|x| x.0 == other).map(|x| x.1) else { continue };
                for q in &e.pairs {
                    let (own, far) = if e.i == id { ((q[0], q[1]), (q[2], q[3])) } else { ((q[2], q[3]), (q[0], q[1])) };
                    if let Some((x, y)) = o.map(far.0, far.1) {
                        p.push([own.0, own.1, x, y]);
                    }
                }
            }
            if let Some(m) = fit(model, &p) {
                t[k].1 = m;
            }
        }
    }
    t.sort_by_key(|x| x.0);
    (start, t)
}

/// Camera directions of a group: rotation from the world to each camera, and the focal length
/// relative to the half diagonal.
#[derive(Clone, Debug)]
pub struct Cameras {
    pub focal: f64,
    pub rotation: Vec<(usize, Mat3)>,
    /// Typical distance of the matches after the adjustment, in pixels.
    pub error: f64,
}

/// Image size with its center and half diagonal.
#[derive(Clone, Copy)]
pub struct Size {
    cx: f64,
    cy: f64,
    r: f64,
}

impl Size {
    pub fn new(w: usize, h: usize) -> Self {
        Self { cx: (w as f64 - 1.0) / 2.0, cy: (h as f64 - 1.0) / 2.0, r: ((w * w + h * h) as f64).sqrt() / 2.0 }
    }
}

/// The rotation that is closest to a matrix.
fn nearest_rotation(m: &Mat3) -> Mat3 {
    let mut r = m.scale(1.0 / m.det().cbrt());
    for _ in 0..20 {
        let Some(i) = r.inverse() else { return Mat3::IDENTITY };
        let t = i.transpose();
        r = Mat3(std::array::from_fn(|k| 0.5 * (r.0[k] + t.0[k])));
    }
    if r.det() > 0.0 { r } else { Mat3::IDENTITY }
}

/// Finds the cameras: the focal length with the most rotation-like homographies, the angles
/// along the spanning tree, and a bundle adjustment of all values together.
pub fn find_cameras(group: &[usize], edges: &[Edge], size: &[Size], known_focal: Option<f64>) -> Option<Cameras> {
    // Homographies between positions relative to the image centers, with the half diagonal as unit.
    let unit = |s: &Size| Mat3([1.0 / s.r, 0.0, -s.cx / s.r, 0.0, 1.0 / s.r, -s.cy / s.r, 0.0, 0.0, 1.0]);
    let relative = |e: &Edge| Some(unit(&size[e.j]).mul(&e.m).mul(&unit(&size[e.i]).inverse()?));
    let turn = |m: &Mat3, f: f64| Mat3::diag(1.0 / f, 1.0 / f, 1.0).mul(m).mul(&Mat3::diag(f, f, 1.0));
    let inside: Vec<&Edge> = edges.iter().filter(|e| group.contains(&e.i)).collect();
    let homographies: Vec<(Mat3, f64)> = inside.iter().filter_map(|e| Some((relative(e)?, e.pairs.len() as f64))).collect();
    let bad = |f: f64| -> f64 {
        homographies
            .iter()
            .map(|(m, w)| {
                let r = turn(m, f);
                let r = r.scale(1.0 / r.det().cbrt());
                let g = r.transpose().mul(&r);
                w * g.0.iter().zip(Mat3::IDENTITY.0).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
            })
            .sum()
    };
    let start_focal = known_focal.unwrap_or_else(|| {
        let grid = |i: usize| 0.4 * 30.0f64.powf(i as f64 / 80.0);
        grid((0..=80).min_by(|&a, &b| bad(grid(a)).total_cmp(&bad(grid(b)))).unwrap_or(30))
    });
    let (start, tree) = spanning_tree(group, edges, None);
    let mut rot: Vec<(usize, Mat3)> = vec![(start, Mat3::IDENTITY)];
    for (p, c) in &tree {
        let parent = rot.iter().find(|x| x.0 == *p)?.1;
        let m = edge_map(edges, *p, *c)?;
        let m = unit(&size[*c]).mul(&m).mul(&unit(&size[*p]).inverse()?);
        rot.push((*c, nearest_rotation(&turn(&m, start_focal)).mul(&parent)));
    }
    let place = |id: usize| rot.iter().position(|x| x.0 == id);
    // At most 120 pairs of each edge keep the adjustment fast.
    let mut obs: Vec<(usize, usize, [f64; 4], f64)> = Vec::new();
    for e in &inside {
        let (Some(a), Some(b)) = (place(e.i), place(e.j)) else { continue };
        let (si, sj) = (&size[e.i], &size[e.j]);
        let step = e.pairs.len().div_ceil(120).max(1);
        for q in e.pairs.iter().step_by(step) {
            let v = [(q[0] - si.cx) / si.r, (q[1] - si.cy) / si.r, (q[2] - sj.cx) / sj.r, (q[3] - sj.cy) / sj.r];
            obs.push((a, b, v, sj.r));
            obs.push((b, a, [v[2], v[3], v[0], v[1]], si.r));
        }
    }
    let n = rot.len();
    let mut x: Vec<f64> = vec![start_focal.ln()];
    rot.iter().skip(1).for_each(|r| x.extend(r.1.rotation_vector()));
    let index = |cam: usize, k: usize| 1 + (cam - 1) * 3 + k;
    let project = |ri: &Mat3, rj: &Mat3, f: f64, u: f64, v: f64| -> Option<(f64, f64)> {
        let y = rj.vec(ri.transpose().vec([u / f, v / f, 1.0]));
        (y[2] > 0.02).then(|| (f * y[0] / y[2], f * y[1] / y[2]))
    };
    let limit = 4.0;
    let evaluate = |x: &[f64]| -> Option<Normal> {
        let f = x[0].exp();
        if !(0.2..60.0).contains(&f) {
            return None;
        }
        let vector = |c: usize| if c == 0 { [0.0; 3] } else { [x[index(c, 0)], x[index(c, 1)], x[index(c, 2)]] };
        let base: Vec<Mat3> = (0..n).map(|c| Mat3::rotation(vector(c))).collect();
        const E: f64 = 1e-6;
        let moved: Vec<[Mat3; 3]> = (0..n)
            .map(|c| {
                std::array::from_fn(|k| {
                    let mut v = vector(c);
                    v[k] += E;
                    Mat3::rotation(v)
                })
            })
            .collect();
        let mut e = Normal::new(x.len());
        for (i, j, q, scale) in &obs {
            let (u, v) = project(&base[*i], &base[*j], f, q[0], q[1])?;
            let (rx, ry) = ((u - q[2]) * scale, (v - q[3]) * scale);
            let r = rx.hypot(ry);
            let w = if r > limit { limit / r } else { 1.0 };
            let mut idx = vec![0];
            let (fu, fv) = project(&base[*i], &base[*j], f * E.exp(), q[0], q[1])?;
            let mut jx = vec![(fu - u) * scale / E];
            let mut jy = vec![(fv - v) * scale / E];
            for (c, first) in [(*i, true), (*j, false)] {
                if c > 0 {
                    for k in 0..3 {
                        let (a, b) = if first { (&moved[c][k], &base[*j]) } else { (&base[*i], &moved[c][k]) };
                        let (pu, pv) = project(a, b, f, q[0], q[1])?;
                        idx.push(index(c, k));
                        jx.push((pu - u) * scale / E);
                        jy.push((pv - v) * scale / E);
                    }
                }
            }
            e.add(&idx, &jx, rx, w);
            e.add(&idx, &jy, ry, w);
            e.cost += if r > limit { 2.0 * limit * r - limit * limit } else { r * r };
        }
        Some(e)
    };
    let (x, cost) = levenberg_marquardt(x, 60, evaluate)?;
    let f = x[0].exp();
    let rotation = rot
        .iter()
        .enumerate()
        .map(|(c, r)| (r.0, if c == 0 { Mat3::IDENTITY } else { Mat3::rotation([x[index(c, 0)], x[index(c, 1)], x[index(c, 2)]]) }))
        .collect();
    Some(Cameras { focal: f, rotation, error: (cost / obs.len().max(1) as f64).sqrt() })
}

/// Turns the world so that the horizon is straight and the middle of the panorama is in front.
fn straighten(c: &mut Cameras) {
    let mut m = vec![0.0; 9];
    let (mut down, mut front) = ([0.0; 3], [0.0; 3]);
    for (_, r) in &c.rotation {
        let row = |k: usize| [r.0[3 * k], r.0[3 * k + 1], r.0[3 * k + 2]];
        let x = row(0);
        for a in 0..3 {
            for b in 0..3 {
                m[a * 3 + b] += x[a] * x[b];
            }
            down[a] += row(1)[a];
            front[a] += row(2)[a];
        }
    }
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let unit = |v: [f64; 3]| {
        let l = dot(v, v).sqrt().max(1e-12);
        v.map(|x| x / l)
    };
    let e = symmetric_eigen(m, 3);
    // The horizontal axes of the cameras lie in one plane. Its normal is the vertical direction.
    // Cameras with the same horizontal axis do not define this plane.
    let mut y = unit(down);
    if e[1].0 > 0.01 * e[2].0 {
        let v = unit([e[0].1[0], e[0].1[1], e[0].1[2]]);
        let v = if dot(v, y) < 0.0 { v.map(|a| -a) } else { v };
        if dot(v, y) > 0.7 {
            y = v;
        }
    }
    let k = dot(front, y);
    let mut z = std::array::from_fn(|i| front[i] - k * y[i]);
    if dot(z, z) < 1e-6 {
        // The images cover all directions. The first camera shows the middle.
        let r = c.rotation[0].1.0;
        let k = r[6] * y[0] + r[7] * y[1] + r[8] * y[2];
        z = std::array::from_fn(|i| r[6 + i] - k * y[i]);
    }
    let z = unit(z);
    let x = [y[1] * z[2] - y[2] * z[1], y[2] * z[0] - y[0] * z[2], y[0] * z[1] - y[1] * z[0]];
    let to_old = Mat3([x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]]);
    for r in &mut c.rotation {
        r.1 = r.1.mul(&to_old);
    }
}

/// How the canvas relates to the images.
#[derive(Clone, Debug)]
pub enum Mapping {
    /// Rotation, focal length in pixels and canvas radius in pixels.
    Camera { projection: Projection, rotation: Mat3, focal: f64, radius: f64 },
    /// From the canvas to the image.
    Plane(Mat3),
}

impl Mapping {
    /// The position in the image for a position on the canvas plane.
    #[inline(always)]
    fn source(&self, x: f64, y: f64, s: &Size) -> (f64, f64) {
        match self {
            Mapping::Plane(m) => m.map(x, y).unwrap_or((f64::NAN, f64::NAN)),
            Mapping::Camera { projection, rotation, focal, radius } => {
                let (u, v) = (x / radius, y / radius);
                let ray = match projection {
                    Projection::Cylindrical => {
                        if u.abs() > std::f64::consts::PI {
                            return (f64::NAN, f64::NAN);
                        }
                        [u.sin(), v, u.cos()]
                    }
                    Projection::Spherical => {
                        if u.abs() > std::f64::consts::PI || v.abs() > std::f64::consts::FRAC_PI_2 {
                            return (f64::NAN, f64::NAN);
                        }
                        [u.sin() * v.cos(), v.sin(), u.cos() * v.cos()]
                    }
                    _ => [u, v, 1.0],
                };
                let p = rotation.vec(ray);
                if p[2] <= 1e-4 { (f64::NAN, f64::NAN) } else { (focal * p[0] / p[2] + s.cx, focal * p[1] / p[2] + s.cy) }
            }
        }
    }

    /// The canvas position of a position in the image. `None` is not visible.
    fn canvas(&self, x: f64, y: f64, s: &Size) -> Option<(f64, f64)> {
        match self {
            Mapping::Plane(m) => m.inverse()?.map(x, y),
            Mapping::Camera { projection, rotation, focal, radius } => {
                let r = rotation.transpose().vec([(x - s.cx) / focal, (y - s.cy) / focal, 1.0]);
                let flat = r[0].hypot(r[2]);
                let (u, v) = match projection {
                    Projection::Cylindrical => (r[0].atan2(r[2]), if flat > 0.05 { r[1] / flat } else { return None }),
                    Projection::Spherical => (r[0].atan2(r[2]), r[1].atan2(flat)),
                    _ if r[2] > 0.12 => (r[0] / r[2], r[1] / r[2]),
                    _ => return None,
                };
                Some((u * radius, v * radius))
            }
        }
    }
}

/// The images on a common canvas.
pub struct Layout {
    pub w: usize,
    pub h: usize,
    /// Images with their place on the canvas.
    pub placed: Vec<(usize, Placed)>,
    maps: Vec<(Mapping, Size)>,
    origin: (f64, f64),
}

/// Largest number of pixels of a panorama.
const MAX_PIXELS: f64 = 100_000_000.0;
const MAX_SIDE: f64 = 16_000.0;

fn bounds(m: &Mapping, s: &Size, w: usize, h: usize) -> Option<[f64; 4]> {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut angle: Option<f64> = None;
    for i in 0..=48 {
        for j in 0..=48 {
            let (x, y) = (i as f64 / 48.0 * w as f64 - 0.5, j as f64 / 48.0 * h as f64 - 0.5);
            let (u, v) = m.canvas(x, y, s)?;
            if let Mapping::Camera { projection: Projection::Cylindrical | Projection::Spherical, radius, .. } = m {
                // An image across the back of the panorama covers both ends of the canvas.
                if angle.is_some_and(|a| (a - u).abs() > radius * std::f64::consts::PI) {
                    b[0] = -radius * std::f64::consts::PI;
                    b[2] = radius * std::f64::consts::PI;
                }
                angle = Some(u);
            }
            b = [b[0].min(u), b[1].min(v), b[2].max(u), b[3].max(v)];
        }
    }
    b.iter().all(|v| v.is_finite()).then_some(b)
}

/// Resamples the images to the canvas.
pub fn layout(frames: &[&Frame], maps: Vec<(usize, Mapping)>) -> Result<Layout, String> {
    let sizes: Vec<Size> = frames.iter().map(|f| Size::new(f.w(), f.h())).collect();
    let find = |maps: &[(usize, Mapping)]| -> Option<Vec<[f64; 4]>> {
        maps.iter().map(|(i, m)| bounds(m, &sizes[*i], frames[*i].w(), frames[*i].h())).collect()
    };
    let mut maps = maps;
    let mut b = find(&maps).ok_or("The images cover a too large angle for this projection. Use `cylindrical` or `spherical`.")?;
    let total = |b: &[[f64; 4]]| {
        b.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    };
    let t = total(&b);
    let (w, h) = (t[2] - t[0], t[3] - t[1]);
    let k = (MAX_PIXELS / (w * h)).sqrt().min(MAX_SIDE / w.max(h)).min(1.0);
    if k < 1.0 {
        for (_, m) in &mut maps {
            match m {
                Mapping::Camera { radius, .. } => *radius *= k,
                Mapping::Plane(m) => *m = m.mul(&Mat3::diag(1.0 / k, 1.0 / k, 1.0)),
            }
        }
        b = find(&maps).ok_or("The images do not fit on the canvas")?;
    }
    let t = total(&b);
    let origin = (t[0].floor(), t[1].floor());
    let (w, h) = ((t[2].ceil() - origin.0).max(1.0) as usize, (t[3].ceil() - origin.1).max(1.0) as usize);
    if k < 0.02 || w > 20_000 || h > 20_000 {
        return Err("The images do not fit together on one canvas".into());
    }
    let mut placed = Vec::new();
    let mut kept = Vec::new();
    for ((i, m), b) in maps.into_iter().zip(&b) {
        let f = frames[i];
        let s = sizes[i];
        let x0 = (b[0].floor() - origin.0).max(0.0) as usize;
        let y0 = (b[1].floor() - origin.1).max(0.0) as usize;
        let pw = ((b[2].ceil() - origin.0) as usize).min(w).saturating_sub(x0).max(1);
        let ph = ((b[3].ceil() - origin.1) as usize).min(h).saturating_sub(y0).max(1);
        let coords = |y: usize, xs: &mut [f32], ys: &mut [f32]| {
            for (x, (u, v)) in xs.iter_mut().zip(ys.iter_mut()).enumerate() {
                let p = m.source((x + x0) as f64 + origin.0, (y + y0) as f64 + origin.1, &s);
                (*u, *v) = (p.0 as f32, p.1 as f32);
            }
        };
        let (rgb, mut cover) = warp(&[&f.rgb[0], &f.rgb[1], &f.rgb[2]], pw, ph, coords);
        if let Some(a) = &f.alpha {
            let ([a], _) = warp(&[a], pw, ph, coords);
            cover.data.par_iter_mut().zip(&a.data).with_min_len(8192).for_each(|(c, a)| *c *= if *a > 0.98 { 1.0 } else { 0.0 });
        }
        let rgb = rgb.map(|p| p.map(|v| v.max(0.0)));
        placed.push((i, Placed { x: x0, y: y0, rgb, cover }));
        kept.push((m, s));
    }
    Ok(Layout { w, h, placed, maps: kept, origin })
}

/// What the panorama function found.
#[derive(Clone, Debug)]
pub struct Report {
    pub projection: Projection,
    /// The image that keeps its place.
    pub reference: usize,
    pub used: Vec<usize>,
    pub focal: Option<f64>,
    /// Typical distance of the matches in pixels.
    pub error: f64,
    pub view_angle: f64,
}

/// Aligns the images and puts them on a canvas.
pub fn assemble(frames: &[&Frame], lum: &[Plane], projection: Projection, known_focal: Option<f64>) -> Result<(Layout, Report), String> {
    let plane = match projection {
        Projection::Collage => Some(Model::Similarity),
        Projection::Reposition => Some(Model::Translation),
        _ => None,
    };
    assemble_with(frames, lum, projection, plane, known_focal, None)
}

/// Puts images on a canvas with known transforms from the canvas plane to each image.
pub fn plane_layout(frames: &[&Frame], maps: Vec<(usize, Mat3)>) -> Result<Layout, String> {
    layout(frames, maps.into_iter().map(|(i, m)| (i, Mapping::Plane(m))).collect())
}

impl Layout {
    /// The canvas position of the center of an image.
    pub fn center_of(&self, image: usize) -> Option<(f64, f64)> {
        let k = self.placed.iter().position(|p| p.0 == image)?;
        let (m, s) = &self.maps[k];
        m.canvas(s.cx, s.cy, s).map(|p| (p.0 - self.origin.0, p.1 - self.origin.1))
    }
}

/// Aligns the images. `plane` selects a transform on a plane in place of a camera that turns, and
/// `first` is the image that keeps its place.
pub fn assemble_with(
    frames: &[&Frame],
    lum: &[Plane],
    projection: Projection,
    plane: Option<Model>,
    known_focal: Option<f64>,
    first: Option<usize>,
) -> Result<(Layout, Report), String> {
    let model = plane.unwrap_or(Model::Homography);
    let edges = find_edges(lum, model);
    let group = largest_group(frames.len(), &edges);
    if group.len() < 2 {
        return Err("The images have no common content. A panorama needs images that overlap by about 30 percent.".into());
    }
    if first.is_some_and(|f| !group.contains(&f)) {
        return Err("The reference image has no common content with the other images".into());
    }
    let edges: Vec<Edge> = edges.into_iter().filter(|e| group.contains(&e.i)).collect();
    let sizes: Vec<Size> = frames.iter().map(|f| Size::new(f.w(), f.h())).collect();
    let planar = |model: Model| {
        let (start, t) = planar_transforms(&group, &edges, model, first);
        let error = {
            let at = |id: usize| t.iter().find(|x| x.0 == id).map_or(Mat3::IDENTITY, |x| x.1);
            let e: Vec<f64> = edges
                .iter()
                .flat_map(|e| {
                    let (a, b) = (at(e.i), at(e.j));
                    e.pairs.iter().filter_map(move |q| {
                        let (p, r) = (a.map(q[0], q[1])?, b.map(q[2], q[3])?);
                        Some((p.0 - r.0).powi(2) + (p.1 - r.1).powi(2))
                    })
                })
                .collect();
            (e.iter().sum::<f64>() / e.len().max(1) as f64).sqrt()
        };
        let maps: Vec<(usize, Mapping)> = t.iter().filter_map(|(i, m)| Some((*i, Mapping::Plane(m.inverse()?)))).collect();
        (maps, error, start)
    };
    if plane.is_some() {
        let (maps, error, reference) = planar(model);
        return Ok((layout(frames, maps)?, Report { projection, reference, used: group.clone(), focal: None, error, view_angle: 0.0 }));
    }
    let cameras = find_cameras(&group, &edges, &sizes, known_focal);
    // A larger error shows that the camera did not only turn.
    let limit = 0.006 * sizes.iter().map(|s| s.r).fold(0.0, f64::max);
    let Some(mut cam) = cameras.filter(|c| c.error < limit.max(4.0)) else {
        // Photos of a flat object from different places do not fit to a camera that only turns.
        let (maps, error, reference) = planar(Model::Homography);
        return Ok((
            layout(frames, maps)?,
            Report { projection: Projection::Perspective, reference, used: group.clone(), focal: None, error, view_angle: 0.0 },
        ));
    };
    straighten(&mut cam);
    let radius = cam.focal * sizes[group[0]].r;
    let maps = |p: Projection| -> Vec<(usize, Mapping)> {
        cam.rotation.iter().map(|(i, r)| (*i, Mapping::Camera { projection: p, rotation: *r, focal: cam.focal * sizes[*i].r, radius })).collect()
    };
    let angles = maps(Projection::Spherical)
        .iter()
        .filter_map(|(i, m)| bounds(m, &sizes[*i], frames[*i].w(), frames[*i].h()))
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    let (wide, tall) = (((angles[2] - angles[0]) / radius).to_degrees(), ((angles[3] - angles[1]) / radius).to_degrees());
    let chosen = match projection {
        // A flat projection stretches the sides of a wide view.
        Projection::Auto if tall > 110.0 => Projection::Spherical,
        Projection::Auto if wide > 85.0 => Projection::Cylindrical,
        Projection::Auto => Projection::Perspective,
        p => p,
    };
    let l = layout(frames, maps(chosen))?;
    let reference = first.unwrap_or(cam.rotation[0].0);
    Ok((l, Report { projection: chosen, reference, used: group, focal: Some(cam.focal), error: cam.error, view_angle: wide }))
}

/// Makes the exposure of the images equal and optionally removes the vignetting of the lens.
pub fn equalize(l: &mut Layout, vignette: bool) {
    let images: Vec<Placed> = l.placed.drain(..).map(|p| p.1).collect();
    let ids: Vec<usize> = (0..images.len()).collect();
    let maps = &l.maps;
    let origin = l.origin;
    let radius = |i: usize, x: f64, y: f64| {
        let (m, s) = &maps[i];
        let p = m.source(x + origin.0, y + origin.1, s);
        let r = ((p.0 - s.cx) / s.r).hypot((p.1 - s.cy) / s.r);
        if r.is_finite() { r } else { 0.0 }
    };
    let (gain, v) = compensate(&images, l.w, l.h, vignette, radius);
    let mut images = images;
    for (i, p) in images.iter_mut().enumerate() {
        let (x0, y0) = (p.x, p.y);
        for (k, c) in p.rgb.iter_mut().enumerate() {
            let g = gain[i][k];
            c.rows_mut(|y, row| {
                for (x, o) in row.iter_mut().enumerate() {
                    let r2 = if v == [0.0; 2] { 0.0 } else { radius(i, (x + x0) as f64, (y + y0) as f64).powi(2) };
                    *o *= (g + v[0] * r2 + v[1] * r2 * r2).exp2() as f32;
                }
            });
        }
    }
    l.placed = ids.into_iter().zip(images).collect();
}

/// Joins the images. The masks show which image each pixel comes from.
pub fn join(l: &mut Layout, blend: bool) -> (Frame, Vec<Plane>) {
    let mut images: Vec<Placed> = l.placed.drain(..).map(|p| p.1).collect();
    let masks = seams(&images, l.w, l.h);
    let (rgb, cover) = if blend {
        multiband(&mut images, &masks, l.w, l.h)
    } else {
        let mut rgb: [Plane; 3] = std::array::from_fn(|_| Plane::new(l.w, l.h, 0.0));
        let mut cover = Plane::new(l.w, l.h, 0.0);
        for (p, m) in images.iter().zip(&masks) {
            for y in 0..p.cover.h.min(l.h - p.y) {
                for x in 0..p.cover.w.min(l.w - p.x) {
                    let i = (y + p.y) * l.w + x + p.x;
                    if m.data[i] > 0.5 {
                        (0..3).for_each(|k| rgb[k].data[i] = p.rgb[k].at(x, y));
                        cover.data[i] = p.cover.at(x, y);
                    }
                }
            }
        }
        (rgb, cover)
    };
    l.placed = images.into_iter().enumerate().collect();
    let opaque = cover.data.iter().all(|c| *c >= 1.0);
    (Frame { rgb, alpha: (!opaque).then_some(cover) }, masks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::color::{SPACES, mul3};
    use crate::studio5::photo::linalg::Rng;
    use crate::studio5::photo::testkit::Scene;

    /// A photo of the scene on a distant wall by a camera that turns. `f` is in pixels.
    fn photo(r: &Mat3, f: f64, w: usize, h: usize, light: f32, noise: f32, seed: u64) -> Frame {
        let c = ((w as f64 - 1.0) / 2.0, (h as f64 - 1.0) / 2.0);
        let t = r.transpose();
        let p = Scene(5).planes(w, h, |x, y| {
            let v = t.vec([(x - c.0) / f, (y - c.1) / f, 1.0]);
            (v[0] / v[2] * f, v[1] / v[2] * f)
        });
        let mut rng = Rng::new(seed);
        let mut rgb = p.map(|p| Plane { w, h, data: p.data.iter().map(|v| (v * light + rng.normal() as f32 * noise).max(0.0)).collect() });
        for i in 0..w * h {
            let v = mul3(&SPACES.srgb_to_work, [rgb[0].data[i], rgb[1].data[i], rgb[2].data[i]]);
            (0..3).for_each(|k| rgb[k].data[i] = v[k].max(0.0));
        }
        Frame { rgb, alpha: None }
    }

    #[test]
    fn a_panorama_in_any_order_agrees_with_the_scene() {
        let (w, h, f) = (300usize, 240usize, 330.0);
        let angle = [(0.0, 0.02), (0.42, -0.03), (-0.40, 0.01), (0.80, 0.03)];
        // The order is mixed, one image is darker, and one image does not belong to the group.
        let cams: Vec<Mat3> = angle.iter().map(|(y, x)| Mat3::rotation([*x, 0.0, 0.0]).mul(&Mat3::rotation([0.0, *y, 0.0]))).collect();
        let mut frames: Vec<Frame> =
            [2usize, 3, 0, 1].iter().map(|&k| photo(&cams[k], f, w, h, if k == 1 { 0.65 } else { 1.0 }, 0.002, k as u64)).collect();
        let other = Scene(77).planes(w, h, |x, y| (x + 4000.0, y));
        frames.push(Frame { rgb: other, alpha: None });
        let refs: Vec<&Frame> = frames.iter().collect();
        let lum: Vec<Plane> = frames.iter().map(Frame::encoded_luminance).collect();
        let (mut l, r) = assemble(&refs, &lum, Projection::Cylindrical, None).unwrap();
        assert_eq!(r.used, vec![0, 1, 2, 3]);
        let truth = f / Size::new(w, h).r;
        assert!((r.focal.unwrap() / truth - 1.0).abs() < 0.03, "{:?} {truth}", r.focal);
        assert!(r.error < 0.8, "{}", r.error);
        // The registration error: a scene point must have the same canvas place in all images.
        let order = [2usize, 3, 0, 1];
        let mut worst = 0.0f64;
        for a in 0..4 {
            for b in 0..4 {
                let (Mapping::Camera { rotation: ra, .. }, Mapping::Camera { rotation: rb, .. }) = (&l.maps[a].0, &l.maps[b].0) else { panic!() };
                let (ia, ib) = (l.placed[a].0, l.placed[b].0);
                let want = cams[order[ib]].mul(&cams[order[ia]].transpose());
                let d = rb.mul(&ra.transpose()).mul(&want.transpose()).rotation_vector();
                worst = worst.max((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * f);
            }
        }
        assert!(worst < 0.5 * 4.0, "largest angle error in pixels: {worst}");
        equalize(&mut l, false);
        let (pano, masks) = join(&mut l, true);
        assert_eq!((masks.len(), masks[0].w), (4, l.w));
        // Compare with the scene in the area that the images cover.
        let m = l.maps[2].0.clone();
        let s = l.maps[2].1;
        let (mut e, mut n) = (0.0f64, 0.0f64);
        let gain = pano.rgb[1].mean();
        for y in (5..l.h - 5).step_by(3) {
            for x in (5..l.w - 5).step_by(3) {
                if pano.alpha.as_ref().is_some_and(|a| a.at(x, y) < 1.0) {
                    continue;
                }
                let p = m.source(x as f64 + l.origin.0, y as f64 + l.origin.1, &s);
                if !p.0.is_finite() {
                    continue;
                }
                let v = cams[order[l.placed[2].0]].transpose().vec([(p.0 - s.cx) / f, (p.1 - s.cy) / f, 1.0]);
                if v[2] < 0.1 {
                    continue;
                }
                let c = mul3(&SPACES.srgb_to_work, Scene(5).at(v[0] / v[2] * f, v[1] / v[2] * f));
                e += (pano.rgb[1].at(x, y).max(0.0).sqrt() as f64 - c[1].max(0.0).sqrt() as f64).powi(2);
                n += 1.0;
            }
        }
        let psnr = 10.0 * (n / e).log10();
        assert!(gain > 0.0 && n > 5000.0 && psnr > 24.0, "PSNR {psnr} with {n} pixels");
    }

    #[test]
    fn images_without_common_content_give_an_error() {
        let a = Frame { rgb: Scene(1).planes(200, 160, |x, y| (x, y)), alpha: None };
        let b = Frame { rgb: Scene(1).planes(200, 160, |x, y| (x + 9000.0, y)), alpha: None };
        let lum = [a.encoded_luminance(), b.encoded_luminance()];
        let e = assemble(&[&a, &b], &lum, Projection::Auto, None).err().unwrap();
        assert!(e.contains("no common content"), "{e}");
    }

    #[test]
    fn collage_and_reposition_move_images_on_a_plane() {
        let turn = Mat3([0.96, -0.12, 130.0, 0.12, 0.96, 20.0, 0.0, 0.0, 1.0]);
        for (p, m) in [(Projection::Collage, turn), (Projection::Reposition, Mat3::translation(140.0, 25.0))] {
            let a = Frame { rgb: Scene(3).planes(240, 200, |x, y| (x, y)), alpha: None };
            let b = Frame { rgb: Scene(3).planes(240, 200, |x, y| m.map(x, y).unwrap()), alpha: None };
            let lum = [a.encoded_luminance(), b.encoded_luminance()];
            let (l, r) = assemble(&[&a, &b], &lum, p, None).unwrap();
            assert!(r.error < 0.5, "{p:?} {}", r.error);
            let (Mapping::Plane(ma), Mapping::Plane(mb)) = (&l.maps[0].0, &l.maps[1].0) else { panic!() };
            let got = ma.mul(&mb.inverse().unwrap());
            for (x, y) in [(0.0, 0.0), (239.0, 199.0)] {
                let (u, v) = (got.map(x, y).unwrap(), m.map(x, y).unwrap());
                assert!((u.0 - v.0).hypot(u.1 - v.1) < 0.5, "{p:?}: {u:?} {v:?}");
            }
        }
    }
}
