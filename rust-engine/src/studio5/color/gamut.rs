//! The surface of a color gamut in Lab.

use super::icc::{Intent, Profile, Space};
use super::spaces::{Vec3, lab_to_srgb, to_u8};
use super::transform::to_lab;

/// The distance from the gray point L = 50 to the surface of a gamut, for each direction.
///
/// The method divides the directions into cells and keeps the largest distance in each cell
/// ("segment maxima", Morovic and Luo 2000). It works for all devices, also when the surface
/// is not a simple image of the device surface, as for four inks.
pub struct Shell {
    /// Angles from the white direction (rows) and hue angles (columns).
    radius: Vec<f64>,
}

pub const ROWS: usize = 24;
pub const COLUMNS: usize = 48;
pub const CENTER: Vec3 = [50.0, 0.0, 0.0];

impl Shell {
    pub fn new(points: impl IntoIterator<Item = Vec3>) -> Shell {
        let mut radius = vec![0.0f64; ROWS * COLUMNS];
        for p in points {
            let d = [p[0] - CENTER[0], p[1], p[2]];
            let r = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if !(r > 1e-9) || !r.is_finite() {
                continue;
            }
            let (row, column) = position(d.map(|v| v / r));
            let cell = (row as usize).min(ROWS - 1) * COLUMNS + (column as usize) % COLUMNS;
            radius[cell] = radius[cell].max(r);
        }
        // An empty cell takes the mean of its neighbors.
        while radius.iter().any(|r| *r <= 0.0) {
            let old = radius.clone();
            let mut changed = false;
            for (i, r) in radius.iter_mut().enumerate().filter(|(_, r)| **r <= 0.0) {
                let (row, column) = (i / COLUMNS, i % COLUMNS);
                let mut near = vec![(row, (column + 1) % COLUMNS), (row, (column + COLUMNS - 1) % COLUMNS)];
                if row > 0 {
                    near.push((row - 1, column));
                }
                if row + 1 < ROWS {
                    near.push((row + 1, column));
                }
                let known: Vec<f64> = near.iter().map(|(r, c)| old[r * COLUMNS + c]).filter(|v| *v > 0.0).collect();
                if !known.is_empty() {
                    *r = known.iter().sum::<f64>() / known.len() as f64;
                    changed = true;
                }
            }
            if !changed {
                radius.fill(1.0);
            }
        }
        Shell { radius }
    }

    /// The distance in the direction of the unit vector `d` in Lab.
    pub fn radius(&self, d: Vec3) -> f64 {
        let (row, column) = position(d);
        // The values belong to the centers of the cells.
        let (row, column) = ((row - 0.5).clamp(0.0, (ROWS - 1) as f64), (column - 0.5).rem_euclid(COLUMNS as f64));
        let (r0, c0) = ((row as usize).min(ROWS - 2), column as usize % COLUMNS);
        let (fr, fc) = (row - r0 as f64, column - column.floor());
        let at = |r: usize, c: usize| self.radius[r * COLUMNS + c % COLUMNS];
        let line = |r: usize| at(r, c0) * (1.0 - fc) + at(r, c0 + 1) * fc;
        line(r0) * (1.0 - fr) + line(r0 + 1) * fr
    }
}

/// The position of a direction in the cells: row from white (0) to black, column from hue 0.
fn position(d: Vec3) -> (f64, f64) {
    use std::f64::consts::{PI, TAU};
    let row = d[0].clamp(-1.0, 1.0).acos() / PI * ROWS as f64;
    let column = d[2].atan2(d[1]).rem_euclid(TAU) / TAU * COLUMNS as f64;
    (row, column)
}

/// A closed surface for the 3D view.
pub struct Mesh {
    /// Lab coordinates.
    pub vertices: Vec<Vec3>,
    /// The sRGB color of each vertex, for the display.
    pub colors: Vec<[u8; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Cubic Lab units.
    pub volume: f64,
}

/// The gamut of a device that can print or show all colors of `profile`. `steps` is the
/// number of cells on each edge of an RGB cube, 2 to 32.
pub fn mesh(profile: &Profile, steps: usize) -> Result<Mesh, String> {
    let lab = to_lab(profile, Intent::RelativeColorimetric)?;
    let n = steps.clamp(2, 32);
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    match profile.space {
        Space::Rgb => {
            // Each face has one channel at 0 or 1.
            for face in 0..6usize {
                let start = vertices.len() as u32;
                for i in 0..=n {
                    for j in 0..=n {
                        let (a, b) = (i as f64 / n as f64, j as f64 / n as f64);
                        let mut c = [0.0; 3];
                        c[face / 2] = (face % 2) as f64;
                        c[(face / 2 + 1) % 3] = a;
                        c[(face / 2 + 2) % 3] = b;
                        vertices.push(lab.eval3(c));
                    }
                }
                let at = |i: usize, j: usize| start + (i * (n + 1) + j) as u32;
                for i in 0..n {
                    for j in 0..n {
                        let quad = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                        let q = if face % 2 == 1 { quad } else { [quad[0], quad[3], quad[2], quad[1]] };
                        triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
                    }
                }
            }
        }
        Space::Cmyk => {
            const N: usize = 13;
            let step = |i: usize| (i % N) as f64 / (N - 1) as f64;
            let shell = Shell::new((0..N.pow(4)).map(|i| {
                let c = lab.eval(&[step(i), step(i / N), step(i / (N * N)), step(i / (N * N * N))]);
                [c[0], c[1], c[2]]
            }));
            let point = |row: f64, column: usize| {
                let (sr, cr) = (row / ROWS as f64 * std::f64::consts::PI).sin_cos();
                let (sc, cc) = ((column % COLUMNS) as f64 / COLUMNS as f64 * std::f64::consts::TAU).sin_cos();
                let d = [cr, sr * cc, sr * sc];
                let r = shell.radius(d);
                [CENTER[0] + d[0] * r, d[1] * r, d[2] * r]
            };
            vertices.push(point(0.0, 0));
            vertices.extend((1..ROWS).flat_map(|r| (0..COLUMNS).map(move |c| (r, c))).map(|(r, c)| point(r as f64, c)));
            vertices.push(point(ROWS as f64, 0));
            let at = |r: usize, c: usize| match r {
                0 => 0,
                ROWS => vertices.len() as u32 - 1,
                _ => (1 + (r - 1) * COLUMNS + c % COLUMNS) as u32,
            };
            for r in 0..ROWS {
                for c in 0..COLUMNS {
                    let q = [at(r, c), at(r + 1, c), at(r + 1, c + 1), at(r, c + 1)];
                    triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]].into_iter().filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]));
                }
            }
        }
        other => return Err(format!("The gamut view needs an RGB or CMYK profile, not {}", other.name())),
    }
    let v = |i: u32| vertices[i as usize];
    let volume = triangles.iter().map(|t| {
        let (a, b, c) = (v(t[0]), v(t[1]), v(t[2]));
        (a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
    });
    let volume = volume.sum::<f64>().abs();
    let colors = vertices.iter().map(|v| to_u8(lab_to_srgb(*v))).collect();
    Ok(Mesh { vertices, colors, triangles, volume })
}
