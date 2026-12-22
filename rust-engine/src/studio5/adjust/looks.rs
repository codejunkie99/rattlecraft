//! Built-in looks for Color Lookup. Each look is a formula. The program calculates its table
//! when a document uses it for the first time, so no table file is necessary.

use std::sync::{Arc, OnceLock};

use super::lut::Lut;
use super::tone::{hsl_to_rgb, lerp, lerp3, luma, max3, min3, rgb_to_hsl, smoothstep, transfer};

/// The name of the look that changes nothing.
pub const NONE: &str = "None";
/// Entries of the tables for each channel.
const SIZE: usize = 33;

pub struct Look {
    pub name: &'static str,
    pub description: &'static str,
    /// Input and output are encoded colors from 0 to 1.
    pub color: fn([f32; 3]) -> [f32; 3],
}

pub static ALL: [Look; 17] = [
    Look { name: NONE, description: "No change", color: |c| c },
    Look { name: "Filmic Contrast", description: "Deep shadows, soft highlights and a small loss of color in the highlights", color: filmic },
    Look { name: "Print Film", description: "Lifted blacks, cool shadows and warm highlights of a cinema print", color: print_film },
    Look { name: "Teal and Orange", description: "Teal shadows against orange highlights and skin", color: teal_orange },
    Look { name: "Bleach Bypass", description: "High contrast and little color, as film with the silver left in it", color: bleach_bypass },
    Look { name: "Golden Hour", description: "Warm light with bright yellow highlights", color: golden_hour },
    Look { name: "Moonlight", description: "Day for night: dark, blue and with little color", color: moonlight },
    Look { name: "Faded Matte", description: "Gray blacks, soft whites and less color", color: faded_matte },
    Look { name: "Warm Vintage", description: "A faded warm print", color: warm_vintage },
    Look { name: "Cross Process", description: "Slide film in the wrong chemistry: green highlights and blue shadows", color: cross_process },
    Look { name: "Two-Color Film", description: "Early color film with only a red and a cyan record", color: two_color },
    Look { name: "Emerald Noir", description: "Dark green tones with a strong contrast", color: emerald },
    Look { name: "Autumn", description: "Greens change to orange and brown", color: autumn },
    Look { name: "Pastel", description: "Light tones and soft colors", color: pastel },
    Look { name: "Infrared", description: "Bright foliage and a dark sky, as infrared film", color: infrared },
    Look { name: "Sepia Print", description: "A brown monochrome print", color: sepia },
    Look { name: "Silver Mono", description: "Black and white with a strong contrast and a dark sky", color: silver },
];

pub fn find(name: &str) -> Option<&'static Look> {
    ALL.iter().find(|l| l.name == name)
}

/// The table of a look. The program keeps it after the first call.
pub fn table(name: &str) -> Option<Arc<Lut>> {
    static TABLES: [OnceLock<Arc<Lut>>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];
    let i = ALL.iter().position(|l| l.name == name)?;
    let make = || Arc::new(Lut::from_fn(name, SIZE, |c| (ALL[i].color)(c).map(|v| v.clamp(0.0, 1.0))));
    Some(crate::studio5::once::once(&TABLES[i], make).clone())
}

// --- Parts of the formulas ---------------------------------------------------------------

/// An S-shaped curve through (0, 0), (0.5, 0.5) and (1, 1). `k` is the slope parameter.
fn s_curve(c: [f32; 3], k: f32) -> [f32; 3] {
    let f = |v: f32| 1.0 / (1.0 + (-k * (v - 0.5)).exp());
    let (low, high) = (f(0.0), f(1.0));
    c.map(|v| (f(v) - low) / (high - low))
}

fn saturate(c: [f32; 3], k: f32) -> [f32; 3] {
    lerp3([luma(c); 3], c, k)
}

/// Adds one color to the shadows and another color to the highlights.
fn split(c: [f32; 3], shadows: [f32; 3], highlights: [f32; 3]) -> [f32; 3] {
    let y = luma(c);
    // The effect ends at pure black and at pure white, so both stay neutral.
    let (s, h) = ((1.0 - y).powi(2) * smoothstep(0.0, 0.15, y), y * y * smoothstep(1.0, 0.85, y));
    std::array::from_fn(|i| c[i] + s * shadows[i] + h * highlights[i])
}

/// Moves black and white to other output values.
fn fade(c: [f32; 3], black: f32, white: f32) -> [f32; 3] {
    c.map(|v| lerp(black, white, v))
}

fn power(c: [f32; 3], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| c[i].clamp(0.0, 1.0).powf(p[i]))
}

// --- Looks -------------------------------------------------------------------------------

fn filmic(c: [f32; 3]) -> [f32; 3] {
    let t = transfer();
    // A rational curve in linear light. It has a toe for the shadows and a long shoulder.
    let f = |x: f32| (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
    let c = t.decode3(c).map(|v| t.encode(f(v * 0.9) / f(0.9)));
    saturate(c, 1.0 - 0.25 * smoothstep(0.7, 1.0, luma(c)))
}

fn print_film(c: [f32; 3]) -> [f32; 3] {
    let c = s_curve(saturate(c, 1.05), 3.5);
    fade(split(c, [-0.02, 0.01, 0.06], [0.05, 0.015, -0.06]), 0.03, 0.97)
}

fn teal_orange(c: [f32; 3]) -> [f32; 3] {
    let c = split(s_curve(c, 3.0), [-0.13, 0.03, 0.09], [0.10, 0.02, -0.12]);
    // Moves the hues toward the axis from orange to teal.
    let [r, g, b] = c;
    let mean = (g + b) * 0.5;
    [r, lerp(g, mean, 0.15), lerp(b, mean, 0.3)]
}

fn bleach_bypass(c: [f32; 3]) -> [f32; 3] {
    // The silver image covers the color image, which is the Overlay blend mode.
    let y = luma(c);
    let over = c.map(|v| if v < 0.5 { 2.0 * v * y } else { 1.0 - 2.0 * (1.0 - v) * (1.0 - y) });
    lerp3(c, saturate(over, 0.6), 0.85)
}

fn golden_hour(c: [f32; 3]) -> [f32; 3] {
    let c = power(c, [0.86, 0.97, 1.22]);
    split(saturate(c, 1.12), [0.02, -0.01, -0.02], [0.08, 0.05, -0.08])
}

fn moonlight(c: [f32; 3]) -> [f32; 3] {
    let c = saturate(c, 0.45);
    let dark = c.map(|v| v.powf(1.5) * 0.72);
    [dark[0] * 0.55, dark[1] * 0.82, (dark[2] * 1.12 + 0.02).min(1.0)]
}

fn faded_matte(c: [f32; 3]) -> [f32; 3] {
    fade(saturate(c, 0.72), 0.11, 0.93)
}

fn warm_vintage(c: [f32; 3]) -> [f32; 3] {
    let c = saturate(s_curve(c, 2.5), 0.75);
    [lerp(0.12, 0.98, c[0]), lerp(0.08, 0.93, c[1]), lerp(0.10, 0.78, c[2])]
}

fn cross_process(c: [f32; 3]) -> [f32; 3] {
    let steep = s_curve(c, 6.0);
    [steep[0], lerp(c[1], steep[1], 0.7) * 0.98 + 0.02, lerp(0.18, 0.80, c[2])]
}

fn two_color(c: [f32; 3]) -> [f32; 3] {
    let t = transfer();
    let [r, g, b] = t.decode3(c);
    // One negative records red, and the other records green and blue. Two dyes print them.
    let (red, cyan) = (0.85 * r + 0.15 * g, 0.7 * g + 0.3 * b);
    t.encode3([0.94 * red + 0.06 * cyan, 0.16 * red + 0.84 * cyan, 0.2 * red + 0.8 * cyan])
}

fn emerald(c: [f32; 3]) -> [f32; 3] {
    let c = s_curve(saturate(c, 0.55), 5.0);
    let tint = [c[0].powf(1.25) * 0.88, c[1], c[2].powf(1.12) * 0.9];
    lerp3(c, tint, 0.9)
}

fn autumn(c: [f32; 3]) -> [f32; 3] {
    let [h, s, l] = rgb_to_hsl(c);
    // Yellow-green and green hues move toward orange. The other hues stay.
    let w = smoothstep(45.0, 80.0, h) * smoothstep(175.0, 140.0, h);
    let out = hsl_to_rgb(lerp(h, 32.0 + (h - 45.0) * 0.12, w), s, l * (1.0 - 0.08 * w * s));
    split(out, [0.02, 0.0, -0.02], [0.04, 0.01, -0.05])
}

fn pastel(c: [f32; 3]) -> [f32; 3] {
    let c = saturate(power(c, [0.72; 3]), 0.62);
    fade(split(c, [0.03, 0.0, 0.05], [0.02, 0.0, 0.0]), 0.10, 1.0)
}

fn infrared(c: [f32; 3]) -> [f32; 3] {
    // Plants reflect infrared light, and the sky does not.
    let y = (-0.5 * c[0] + 1.75 * c[1] - 0.25 * c[2]).clamp(0.0, 1.0);
    s_curve([y; 3], 3.0).map(|v| v * 0.97 + 0.03 * luma(c))
}

fn sepia(c: [f32; 3]) -> [f32; 3] {
    let y = s_curve([luma(c); 3], 2.5)[0];
    [y.powf(0.78), y.powf(1.02), y.powf(1.42) * 0.92]
}

fn silver(c: [f32; 3]) -> [f32; 3] {
    // A red filter makes the sky dark. The colorful parts lose a little light.
    let y = 0.62 * c[0] + 0.32 * c[1] + 0.06 * c[2] - 0.05 * (max3(c) - min3(c));
    s_curve([y.max(0.0); 3], 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_have_unique_names_and_stay_in_range() {
        let mut names: Vec<_> = ALL.iter().map(|l| l.name).collect();
        names.dedup();
        assert_eq!((names.len(), ALL[0].name), (17, NONE));
        for l in &ALL {
            let t = table(l.name).unwrap();
            assert!(t.validate().is_ok() && t.cube.as_ref().unwrap().size == SIZE);
            assert!(t.cube.as_ref().unwrap().data.iter().flatten().all(|v| (0.0..=1.0).contains(v)), "{}", l.name);
            // The table does not become darker when gray becomes lighter.
            let gray: Vec<f32> = (0..=255).map(|i| luma(t.eval([i as f32 / 255.0; 3]))).collect();
            assert!(gray.windows(2).all(|w| w[1] >= w[0] - 1e-4), "{}", l.name);
            assert!(gray[0] < 0.15 && gray[255] > 0.55, "{} {} {}", l.name, gray[0], gray[255]);
            let probe = [0.7, 0.45, 0.2];
            assert_eq!(l.name == NONE, (0..3).all(|i| (t.eval(probe)[i] - probe[i]).abs() < 1e-5), "{}", l.name);
        }
        assert!(find("x").is_none() && table("x").is_none());
        assert!(Arc::ptr_eq(&table("Autumn").unwrap(), &table("Autumn").unwrap()), "the table exists only once");
    }

    #[test]
    fn some_looks_have_calculated_values() {
        // Faded Matte: black is 0.11, white is 0.93, and gray stays neutral.
        let t = table("Faded Matte").unwrap();
        for (v, want) in [(0.0, 0.11), (0.5, 0.52), (1.0, 0.93)] {
            let c = t.eval([v; 3]);
            assert!(c.iter().all(|x| (x - want).abs() < 1e-5), "{c:?}");
        }
        // Silver Mono has no color. A blue sky is darker than a gray with the same luminosity.
        let t = table("Silver Mono").unwrap();
        let sky = t.eval([0.3, 0.5, 0.9]);
        assert!(sky[0] == sky[1] && sky[1] == sky[2] && sky[0] < t.eval([luma([0.3, 0.5, 0.9]); 3])[0]);
        // Teal and Orange: a dark gray is teal and a light gray is orange.
        let t = table("Teal and Orange").unwrap();
        let (dark, bright) = (t.eval([0.3; 3]), t.eval([0.8; 3]));
        assert!(dark[2] > dark[0] + 0.03 && bright[0] > bright[2] + 0.05, "{dark:?} {bright:?}");
    }
}
