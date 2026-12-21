//! The surface of a color gamut in Lab.

use super::spaces::Vec3;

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
