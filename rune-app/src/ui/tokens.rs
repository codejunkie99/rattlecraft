//! Design tokens: colors, type styles and sizes. No other file contains a literal color of the interface.
//!
//! The interface is neutral gray, so that it does not change how a person sees the picture. One accent color
//! marks selection, focus and switches. Gray levels show depth (stage, chrome, panel, raised). Borders are thin.

use rune::{Color, TextStyle};

/// sRGB (IEC 61966-2-1) to linear light. `rune::Color` holds linear components and straight alpha.
#[rustfmt::skip]
const SRGB_TO_LINEAR: [f32; 256] = [
    0.000000, 0.000304, 0.000607, 0.000911, 0.001214, 0.001518, 0.001821, 0.002125,
    0.002428, 0.002732, 0.003035, 0.003347, 0.003677, 0.004025, 0.004391, 0.004777,
    0.005182, 0.005605, 0.006049, 0.006512, 0.006995, 0.007499, 0.008023, 0.008568,
    0.009134, 0.009721, 0.010330, 0.010960, 0.011612, 0.012286, 0.012983, 0.013702,
    0.014444, 0.015209, 0.015996, 0.016807, 0.017642, 0.018500, 0.019382, 0.020289,
    0.021219, 0.022174, 0.023153, 0.024158, 0.025187, 0.026241, 0.027321, 0.028426,
    0.029557, 0.030713, 0.031896, 0.033105, 0.034340, 0.035601, 0.036889, 0.038204,
    0.039546, 0.040915, 0.042311, 0.043735, 0.045186, 0.046665, 0.048172, 0.049707,
    0.051269, 0.052861, 0.054480, 0.056128, 0.057805, 0.059511, 0.061246, 0.063010,
    0.064803, 0.066626, 0.068478, 0.070360, 0.072272, 0.074214, 0.076185, 0.078187,
    0.080220, 0.082283, 0.084376, 0.086500, 0.088656, 0.090842, 0.093059, 0.095307,
    0.097587, 0.099899, 0.102242, 0.104616, 0.107023, 0.109462, 0.111932, 0.114435,
    0.116971, 0.119538, 0.122139, 0.124772, 0.127438, 0.130136, 0.132868, 0.135633,
    0.138432, 0.141263, 0.144128, 0.147027, 0.149960, 0.152926, 0.155926, 0.158961,
    0.162029, 0.165132, 0.168269, 0.171441, 0.174647, 0.177888, 0.181164, 0.184475,
    0.187821, 0.191202, 0.194618, 0.198069, 0.201556, 0.205079, 0.208637, 0.212231,
    0.215861, 0.219526, 0.223228, 0.226966, 0.230740, 0.234551, 0.238398, 0.242281,
    0.246201, 0.250158, 0.254152, 0.258183, 0.262251, 0.266356, 0.270498, 0.274677,
    0.278894, 0.283149, 0.287441, 0.291771, 0.296138, 0.300544, 0.304987, 0.309469,
    0.313989, 0.318547, 0.323143, 0.327778, 0.332452, 0.337164, 0.341914, 0.346704,
    0.351533, 0.356400, 0.361307, 0.366253, 0.371238, 0.376262, 0.381326, 0.386429,
    0.391572, 0.396755, 0.401978, 0.407240, 0.412543, 0.417885, 0.423268, 0.428690,
    0.434154, 0.439657, 0.445201, 0.450786, 0.456411, 0.462077, 0.467784, 0.473531,
    0.479320, 0.485150, 0.491021, 0.496933, 0.502886, 0.508881, 0.514918, 0.520996,
    0.527115, 0.533276, 0.539479, 0.545724, 0.552011, 0.558340, 0.564712, 0.571125,
    0.577580, 0.584078, 0.590619, 0.597202, 0.603827, 0.610496, 0.617207, 0.623960,
    0.630757, 0.637597, 0.644480, 0.651406, 0.658375, 0.665387, 0.672443, 0.679542,
    0.686685, 0.693872, 0.701102, 0.708376, 0.715694, 0.723055, 0.730461, 0.737910,
    0.745404, 0.752942, 0.760525, 0.768151, 0.775822, 0.783538, 0.791298, 0.799103,
    0.806952, 0.814847, 0.822786, 0.830770, 0.838799, 0.846873, 0.854993, 0.863157,
    0.871367, 0.879622, 0.887923, 0.896269, 0.904661, 0.913099, 0.921582, 0.930111,
    0.938686, 0.947307, 0.955973, 0.964686, 0.973445, 0.982251, 0.991102, 1.000000,
];

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color { r: SRGB_TO_LINEAR[r as usize], g: SRGB_TO_LINEAR[g as usize], b: SRGB_TO_LINEAR[b as usize], a }
}

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    rgba(r, g, b, 1.0)
}

/// `0xRRGGBB`.
pub const fn hex(v: u32) -> Color {
    rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn white(a: f32) -> Color {
    rgba(255, 255, 255, a)
}

const fn black(a: f32) -> Color {
    rgba(0, 0, 0, a)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Palette {
    #[default]
    Dark,
    Medium,
    Gray,
    Light,
}

impl Palette {
    pub const ALL: [Palette; 4] = [Palette::Dark, Palette::Medium, Palette::Gray, Palette::Light];

    pub fn label(self) -> &'static str {
        match self {
            Palette::Dark => "Dark",
            Palette::Medium => "Medium",
            Palette::Gray => "Gray",
            Palette::Light => "Light",
        }
    }

    pub fn theme(self) -> &'static Theme {
        match self {
            Palette::Dark => &DARK,
            Palette::Medium => &MEDIUM,
            Palette::Gray => &GRAY,
            Palette::Light => &LIGHT,
        }
    }
}

/// The colors of one palette. Each name says where the color is used.
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    /// Area around the document.
    pub stage: Color,
    /// Bars and rails.
    pub chrome: Color,
    /// Dock and lists.
    pub panel: Color,
    /// Popovers, dialogs and the task bar.
    pub raised: Color,
    /// Fields and secondary buttons.
    pub control: Color,
    pub control_hover: Color,
    /// Transparent layers over chrome, panel and raised.
    pub hover: Color,
    pub press: Color,
    pub selection: Color,
    pub line: Color,
    pub line_strong: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub accent: Color,
    pub accent_hover: Color,
    /// Accent for text and icons on a panel.
    pub accent_text: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub ok: Color,
    /// The one main button of a view.
    pub primary: Color,
    pub primary_hover: Color,
    pub on_primary: Color,
    pub knob: Color,
    pub track: Color,
    pub shadow: Color,
    /// Dim layer behind a modal dialog.
    pub scrim: Color,
}

pub const DARK: Theme = Theme {
    dark: true,
    stage: hex(0x151515),
    chrome: hex(0x1c1c1c),
    panel: hex(0x212121),
    raised: hex(0x282828),
    control: hex(0x2c2c2c),
    control_hover: hex(0x353535),
    hover: white(0.055),
    press: white(0.09),
    selection: rgba(91, 141, 239, 0.20),
    line: white(0.07),
    line_strong: white(0.12),
    text: hex(0xececec),
    text2: hex(0xb4b4b4),
    text3: hex(0x949494),
    accent: hex(0x5b8def),
    accent_hover: hex(0x6d9af2),
    accent_text: hex(0x8fb2f8),
    on_accent: hex(0x0d1424),
    danger: hex(0xe87f7a),
    ok: hex(0x6cc495),
    primary: hex(0xececec),
    primary_hover: hex(0xffffff),
    on_primary: hex(0x161616),
    knob: hex(0xf2f2f2),
    track: hex(0x3b3b3b),
    shadow: black(0.45),
    scrim: black(0.42),
};

pub const MEDIUM: Theme = Theme {
    dark: true,
    stage: hex(0x282828),
    chrome: hex(0x363636),
    panel: hex(0x3c3c3c),
    raised: hex(0x444444),
    control: hex(0x494949),
    control_hover: hex(0x535353),
    hover: white(0.06),
    press: white(0.10),
    selection: rgba(110, 158, 246, 0.24),
    line: white(0.075),
    line_strong: white(0.14),
    text: hex(0xf2f2f2),
    text2: hex(0xd6d6d6),
    text3: hex(0xb9b9b9),
    accent: hex(0x6e9ef6),
    accent_hover: hex(0x83acf8),
    accent_text: hex(0xc3d6fd),
    on_accent: hex(0x0d1424),
    danger: hex(0xf5a6a1),
    ok: hex(0x86d6aa),
    primary: hex(0xf2f2f2),
    primary_hover: hex(0xffffff),
    on_primary: hex(0x1c1c1c),
    knob: hex(0xf7f7f7),
    track: hex(0x5a5a5a),
    shadow: black(0.42),
    scrim: black(0.40),
};

pub const GRAY: Theme = Theme {
    dark: false,
    stage: hex(0x9a9a9a),
    chrome: hex(0xc9c9c9),
    panel: hex(0xd2d2d2),
    raised: hex(0xe0e0e0),
    control: hex(0xc2c2c2),
    control_hover: hex(0xb7b7b7),
    hover: black(0.05),
    press: black(0.10),
    selection: rgba(38, 92, 196, 0.17),
    line: black(0.11),
    line_strong: black(0.20),
    text: hex(0x161616),
    text2: hex(0x363636),
    text3: hex(0x4a4a4a),
    accent: hex(0x265cc4),
    accent_hover: hex(0x1f50ae),
    accent_text: hex(0x173c84),
    on_accent: hex(0xffffff),
    danger: hex(0x94221d),
    ok: hex(0x145636),
    primary: hex(0x1c1c1c),
    primary_hover: hex(0x000000),
    on_primary: hex(0xfafafa),
    knob: hex(0xffffff),
    track: hex(0xa6a6a6),
    shadow: black(0.24),
    scrim: black(0.26),
};

pub const LIGHT: Theme = Theme {
    dark: false,
    stage: hex(0xd3d3d3),
    chrome: hex(0xf3f3f3),
    panel: hex(0xfafafa),
    raised: hex(0xffffff),
    control: hex(0xececec),
    control_hover: hex(0xe2e2e2),
    hover: black(0.045),
    press: black(0.08),
    selection: rgba(47, 107, 221, 0.13),
    line: black(0.09),
    line_strong: black(0.15),
    text: hex(0x1a1a1a),
    text2: hex(0x4b4b4b),
    text3: hex(0x666666),
    accent: hex(0x2f6bdd),
    accent_hover: hex(0x265cc4),
    accent_text: hex(0x2459bd),
    on_accent: hex(0xffffff),
    danger: hex(0xb8342e),
    ok: hex(0x22704a),
    primary: hex(0x1c1c1c),
    primary_hover: hex(0x000000),
    on_primary: hex(0xfafafa),
    knob: hex(0xffffff),
    track: hex(0xcfcfcf),
    shadow: black(0.18),
    scrim: black(0.24),
};

// Type. Inter for the interface, JetBrains Mono only for code.
pub const TY: TextStyle = TextStyle::new(12.0, 450.0);
pub const TY_MED: TextStyle = TextStyle::new(12.0, 500.0);
pub const TY_SEMI: TextStyle = TextStyle::new(12.0, 600.0);
pub const TY_SMALL: TextStyle = TextStyle::new(11.0, 450.0);
pub const TY_SMALL_MED: TextStyle = TextStyle::new(11.0, 500.0);
pub const TY_TITLE: TextStyle = TextStyle::new(13.0, 600.0);
pub const TY_HEAD: TextStyle = TextStyle::new(15.0, 600.0);
pub const TY_CODE: TextStyle = TextStyle::new(12.0, 450.0).mono();

/// Sizes in logical pixels. The grid is 4 pixels.
pub mod size {
    pub const TITLE_H: f32 = 40.0;
    pub const OPTIONS_H: f32 = 40.0;
    pub const TABS_H: f32 = 32.0;
    pub const STATUS_H: f32 = 24.0;
    pub const TOOLS_W: f32 = 44.0;
    pub const DOCK_W: f32 = 288.0;
    pub const RAIL_W: f32 = 40.0;
    pub const RULER: f32 = 18.0;
    /// Upper panel of the dock.
    pub const DOCK_TOP_H: f32 = 360.0;
    pub const HEADER_H: f32 = 36.0;
    pub const ROW_H: f32 = 36.0;
    /// Inner padding of panels and dialogs.
    pub const PAD: f32 = 12.0;
    /// Fields in panels and bars.
    pub const FIELD_H: f32 = 24.0;
    /// Buttons in bars and dialogs.
    pub const BUTTON_H: f32 = 28.0;
    pub const MENU_ROW_H: f32 = 26.0;
    pub const R_FIELD: f32 = 5.0;
    pub const R_BUTTON: f32 = 6.0;
    pub const R_POPOVER: f32 = 9.0;
    pub const R_DIALOG: f32 = 12.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(top: Color, base: Color) -> [f32; 3] {
        // The framework blends encoded sRGB values.
        let mix = |t: f32, b: f32| {
            let e = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            let d = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            d(e(t) * top.a + e(b) * (1.0 - top.a))
        };
        [mix(top.r, base.r), mix(top.g, base.g), mix(top.b, base.b)]
    }

    fn luminance(c: [f32; 3]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    fn contrast(a: Color, base: [f32; 3]) -> f32 {
        let (x, y) = (luminance([a.r, a.g, a.b]), luminance(base));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        for p in Palette::ALL {
            let t = p.theme();
            for (surface_name, surface) in [("chrome", t.chrome), ("panel", t.panel), ("raised", t.raised), ("control", t.control)] {
                let plain = [surface.r, surface.g, surface.b];
                for (name, c) in [("text", t.text), ("text2", t.text2), ("text3", t.text3)] {
                    let k = contrast(c, plain);
                    assert!(k >= 4.5, "{} {name} on {surface_name}: {k:.2}", p.label());
                }
            }
            for surface in [t.chrome, t.panel, t.raised] {
                let sel = over(t.selection, surface);
                for (name, c) in [("text", t.text), ("text2", t.text2), ("accent_text", t.accent_text)] {
                    let k = contrast(c, sel);
                    assert!(k >= 4.5, "{} {name} on selection: {k:.2}", p.label());
                }
                for (name, c) in [("danger", t.danger), ("ok", t.ok), ("accent_text", t.accent_text)] {
                    let k = contrast(c, [surface.r, surface.g, surface.b]);
                    assert!(k >= 4.5, "{} {name}: {k:.2}", p.label());
                }
            }
            let on = |c: Color| [c.r, c.g, c.b];
            for (name, fg, bg) in [
                ("on_primary", t.on_primary, t.primary),
                ("on_primary hover", t.on_primary, t.primary_hover),
                ("on_accent", t.on_accent, t.accent),
                ("on_accent hover", t.on_accent, t.accent_hover),
            ] {
                let k = contrast(fg, on(bg));
                assert!(k >= 4.5, "{} {name}: {k:.2}", p.label());
            }
            // Parts of controls need 3:1 against the surface around them.
            let k = contrast(t.accent, on(t.panel));
            assert!(k >= 3.0, "{} accent on panel: {k:.2}", p.label());
        }
    }
}
