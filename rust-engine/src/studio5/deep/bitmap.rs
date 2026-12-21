//! Gray to black and white: threshold, pattern, error diffusion and halftone screens.

use rayon::prelude::*;

use super::palette::bayer8;

/// The form of a halftone dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Round,
    Diamond,
    Ellipse,
    Line,
    Square,
    Cross,
}

impl Dot {
    pub const NAMES: &'static [&'static str] = &["round", "diamond", "ellipse", "line", "square", "cross"];

    pub fn from_name(name: &str) -> Result<Self, String> {
        Ok(match name {
            "round" => Dot::Round,
            "diamond" => Dot::Diamond,
            "ellipse" => Dot::Ellipse,
            "line" => Dot::Line,
            "square" => Dot::Square,
            "cross" => Dot::Cross,
            _ => return Err(format!("Unknown dot shape `{name}`. Use one of: {}", Self::NAMES.join(", "))),
        })
    }

    /// The order in which a cell becomes black. `u` and `v` are in -0.5..0.5.
    fn spot(self, u: f32, v: f32) -> f32 {
        let (u, v) = (u.abs(), v.abs());
        match self {
            Dot::Round => u * u + v * v,
            Dot::Diamond => u + v,
            Dot::Ellipse => u * u + 2.25 * v * v,
            Dot::Line => v,
            Dot::Square => u.max(v),
            Dot::Cross => u.min(v),
        }
    }
}

/// How a gray value becomes black and white pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screen {
    /// Values of this level and above are white.
    Threshold(f32),
    /// The ordered 8x8 pattern.
    Pattern,
    /// Floyd and Steinberg.
    Diffusion,
    /// `cell` is the distance between two lines of dots in pixels. `angle` is in degrees.
    Halftone { cell: f32, angle: f32, dot: Dot },
}

/// Converts encoded gray values to 0 (black) and 255 (white). Pixels with `skip` do not take
/// part in the error diffusion and become white.
pub fn render(gray: &[f32], skip: impl Fn(usize) -> bool + Sync, w: usize, screen: Screen) -> Vec<u8> {
    let w = w.max(1);
    let mut out = vec![255u8; gray.len()];
    let bit = |white: bool| if white { 255 } else { 0 };
    let level: Box<dyn Fn(usize, usize) -> f32 + Sync> = match screen {
        Screen::Diffusion => {
            diffuse(gray, &skip, w, &mut out);
            return out;
        }
        Screen::Threshold(t) => Box::new(move |_, _| t),
        Screen::Pattern => Box::new(|x, y| (bayer8(x, y) as f32 + 0.5) / 64.0),
        Screen::Halftone { cell, angle, dot } => {
            let table = coverage_table(dot);
            let (sin, cos) = angle.to_radians().sin_cos();
            let cell = cell.max(1.0);
            Box::new(move |x, y| {
                let (px, py) = ((x as f32 + 0.5) / cell, (y as f32 + 0.5) / cell);
                let (u, v) = (px * cos + py * sin, py * cos - px * sin);
                let value = dot.spot(u - u.round(), v - v.round());
                // The part of the cell that becomes black before this position.
                let rank = table.partition_point(|t| *t < value) as f32 / table.len() as f32;
                1.0 - rank
            })
        }
    };
    out.par_chunks_mut(w).zip(gray.par_chunks(w)).enumerate().for_each(|(y, (row, src))| {
        for (x, (o, g)) in row.iter_mut().zip(src).enumerate() {
            if !skip(y * w + x) {
                *o = bit(*g >= level(x, y));
            }
        }
    });
    out
}

/// The values of the dot function for equal parts of the cell, in ascending order. The rank of
/// a value is the part of the cell with smaller values. So the mean of the screen is equal to
/// the gray value for each dot shape.
fn coverage_table(dot: Dot) -> Vec<f32> {
    const N: usize = 128;
    let at = |i: usize| (i as f32 + 0.5) / N as f32 - 0.5;
    let mut v: Vec<f32> = (0..N * N).map(|i| dot.spot(at(i % N), at(i / N))).collect();
    v.sort_unstable_by(f32::total_cmp);
    v.into_iter().skip(8).step_by(16).collect()
}

fn diffuse(gray: &[f32], skip: &impl Fn(usize) -> bool, w: usize, out: &mut [u8]) {
    let mut now = vec![0.0f32; w + 2];
    let mut next = vec![0.0f32; w + 2];
    for (y, row) in gray.chunks(w).enumerate() {
        next.fill(0.0);
        let back = y % 2 == 1;
        for step in 0..row.len() {
            let x = if back { row.len() - 1 - step } else { step };
            let i = y * w + x;
            if skip(i) {
                continue;
            }
            let want = row[x].clamp(0.0, 1.0) + now[x + 1];
            let white = want >= 0.5;
            out[i] = if white { 255 } else { 0 };
            let e = want - if white { 1.0 } else { 0.0 };
            let (ahead, behind) = if back { (x, x + 2) } else { (x + 2, x) };
            now[ahead] += e * (7.0 / 16.0);
            next[behind] += e * (3.0 / 16.0);
            next[x + 1] += e * (5.0 / 16.0);
            next[ahead] += e * (1.0 / 16.0);
        }
        std::mem::swap(&mut now, &mut next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOTS: [Dot; 6] = [Dot::Round, Dot::Diamond, Dot::Ellipse, Dot::Line, Dot::Square, Dot::Cross];

    fn mean(gray: f32, screen: Screen) -> f64 {
        let v = render(&vec![gray; 240 * 240], |_| false, 240, screen);
        assert!(v.iter().all(|v| *v == 0 || *v == 255));
        v.iter().map(|v| *v as f64).sum::<f64>() / 255.0 / v.len() as f64
    }

    #[test]
    fn each_screen_keeps_the_mean_tone() {
        for g in [0.0f32, 0.05, 0.2, 0.5, 0.75, 0.9, 1.0] {
            assert!((mean(g, Screen::Pattern) - g as f64).abs() < 0.01, "pattern {g}");
            assert!((mean(g, Screen::Diffusion) - g as f64).abs() < 0.004, "diffusion {g}");
            for dot in DOTS {
                for (cell, angle) in [(6.0, 45.0), (9.7, 15.0), (12.0, 0.0), (5.3, 75.0)] {
                    let m = mean(g, Screen::Halftone { cell, angle, dot });
                    // The dots of a screen that is parallel to the pixels are all equal. A
                    // square of 12 pixels grows by up to 44 pixels in one step, and the
                    // error is not larger than half of this step.
                    let limit = if angle == 0.0 { 22.0 / 144.0 + 1e-6 } else { 0.03 };
                    assert!((m - g as f64).abs() < limit, "{dot:?} {cell} {angle}: {m} for {g}");
                }
            }
        }
    }

    #[test]
    fn the_threshold_has_a_sharp_limit() {
        let gray = [0.0, 0.499, 0.5, 0.501, 1.0];
        assert_eq!(render(&gray, |_| false, 5, Screen::Threshold(0.5)), [0, 0, 255, 255, 255]);
        assert_eq!(render(&gray, |i| i == 0, 5, Screen::Threshold(0.9)), [255, 0, 0, 0, 255]);
        assert!(render(&[], |_| false, 0, Screen::Diffusion).is_empty());
    }

    #[test]
    fn halftone_dots_repeat_and_grow_from_the_center() {
        let screen = |g: f32, dot| render(&vec![g; 48 * 48], |_| false, 48, Screen::Halftone { cell: 12.0, angle: 0.0, dot });
        for dot in DOTS {
            let a = screen(0.6, dot);
            for y in 0..36 {
                for x in 0..36 {
                    assert_eq!(a[y * 48 + x], a[y * 48 + x + 12], "{dot:?}");
                    assert_eq!(a[y * 48 + x], a[(y + 12) * 48 + x], "{dot:?}");
                }
            }
            // A darker tone only adds black pixels.
            let b = screen(0.3, dot);
            assert!(a.iter().zip(&b).all(|(a, b)| *a >= *b), "{dot:?}");
        }
        // The line screen has complete black rows.
        let line = screen(0.5, Dot::Line);
        assert!((0..48).all(|y| line[y * 48..(y + 1) * 48].iter().all(|v| *v == line[y * 48])));
        for (n, d) in Dot::NAMES.iter().zip(DOTS) {
            assert_eq!(Dot::from_name(n).unwrap(), d);
        }
        assert!(Dot::from_name("star").is_err());
    }
}
