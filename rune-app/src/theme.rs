//! Design tokens matching `storytold/photocraft`'s 4 authentic Photoshop 2026 brightness
//! palettes (`ProMedium` default, `ProDark`, `ProLightGray`, `ProLight`), crisp typography
//! styles, and minimal Lucide-style stroke SVG icons for RattleCraft in `anomalyco/rune`.

use rune::{Color, Icon, TextStyle};

/// Exact IEC 61966-2-1 sRGB → linear RGB table (`rune::Color` stores linear sRGB with straight alpha).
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

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color {
        r: SRGB_TO_LINEAR[r as usize],
        g: SRGB_TO_LINEAR[g as usize],
        b: SRGB_TO_LINEAR[b as usize],
        a,
    }
}

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    rgba(r, g, b, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudioPalette {
    ProMedium,
    ProDark,
    ProLightGray,
    ProLight,
}

impl StudioPalette {
    pub fn is_dark(self) -> bool {
        matches!(self, StudioPalette::ProMedium | StudioPalette::ProDark)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            StudioPalette::ProMedium => "Med",
            StudioPalette::ProDark => "Dark",
            StudioPalette::ProLightGray => "Gray",
            StudioPalette::ProLight => "Light",
        }
    }

    pub fn next(self) -> Self {
        match self {
            StudioPalette::ProMedium => StudioPalette::ProDark,
            StudioPalette::ProDark => StudioPalette::ProLightGray,
            StudioPalette::ProLightGray => StudioPalette::ProLight,
            StudioPalette::ProLight => StudioPalette::ProMedium,
        }
    }

    pub fn tokens(self) -> &'static StudioTheme {
        match self {
            StudioPalette::ProMedium => &PRO_MEDIUM,
            StudioPalette::ProDark => &PRO_DARK,
            StudioPalette::ProLightGray => &PRO_LIGHT_GRAY,
            StudioPalette::ProLight => &PRO_LIGHT,
        }
    }
}

#[derive(Clone, Copy)]
pub struct StudioTheme {
    pub dark: bool,
    pub stage_bg: Color,
    pub dock_bg: Color,
    pub tab_strip: Color,
    pub panel_bg: Color,
    pub bar_bg: Color,
    pub card_bg: Color,
    pub input_bg: Color,
    pub hover: Color,
    pub active_tint: Color,
    pub row_selected: Color,
    pub histogram_bg: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub success: Color,
    pub success_tint: Color,
    #[allow(dead_code)]
    pub warn: Color,
    pub danger: Color,
    pub shadow: Color,
}

// Sampled directly from `photocraft/crates/ui-egui/src/theme.rs` (Photoshop 2026 default ProMedium)
pub const PRO_MEDIUM: StudioTheme = StudioTheme {
    dark: true,
    stage_bg: rgb(40, 40, 40),
    dock_bg: rgb(66, 66, 66),
    tab_strip: rgb(74, 74, 74),
    panel_bg: rgb(83, 83, 83),
    bar_bg: rgb(83, 83, 83),
    card_bg: rgb(83, 83, 83),
    input_bg: rgb(69, 69, 69),
    hover: rgb(98, 98, 98),
    active_tint: rgba(55, 142, 240, 0.28),
    row_selected: rgb(107, 107, 107),
    histogram_bg: rgb(40, 40, 40),
    border: rgb(62, 62, 62),
    border_strong: rgb(104, 104, 104),
    text: rgb(238, 238, 238),
    text_secondary: rgb(212, 212, 212),
    text_muted: rgb(168, 168, 168),
    accent: rgb(55, 142, 240),
    accent_hover: rgb(39, 122, 218),
    success: rgb(74, 222, 128),
    success_tint: rgba(74, 222, 128, 0.16),
    warn: rgb(232, 176, 70),
    danger: rgb(236, 91, 98),
    shadow: rgba(0, 0, 0, 0.58),
};

// PhotoCraft `Palette::Pro` (darkest neutral charcoal)
pub const PRO_DARK: StudioTheme = StudioTheme {
    dark: true,
    stage_bg: rgb(40, 40, 40),
    dock_bg: rgb(30, 30, 30),
    tab_strip: rgb(38, 38, 38),
    panel_bg: rgb(50, 50, 50),
    bar_bg: rgb(50, 50, 50),
    card_bg: rgb(50, 50, 50),
    input_bg: rgb(36, 36, 36),
    hover: rgb(66, 66, 66),
    active_tint: rgba(55, 142, 240, 0.26),
    row_selected: rgb(82, 82, 82),
    histogram_bg: rgb(32, 32, 32),
    border: rgb(30, 30, 30),
    border_strong: rgb(74, 74, 74),
    text: rgb(222, 222, 222),
    text_secondary: rgb(178, 178, 178),
    text_muted: rgb(128, 128, 128),
    accent: rgb(55, 142, 240),
    accent_hover: rgb(39, 122, 218),
    success: rgb(52, 211, 153),
    success_tint: rgba(52, 211, 153, 0.14),
    warn: rgb(232, 176, 70),
    danger: rgb(236, 91, 98),
    shadow: rgba(0, 0, 0, 0.60),
};

// PhotoCraft `Palette::ProLightGray` (#B8B8B8 panels, mid-gray stage)
pub const PRO_LIGHT_GRAY: StudioTheme = StudioTheme {
    dark: false,
    stage_bg: rgb(160, 160, 160),
    dock_bg: rgb(168, 168, 168),
    tab_strip: rgb(170, 170, 170),
    panel_bg: rgb(184, 184, 184),
    bar_bg: rgb(184, 184, 184),
    card_bg: rgb(184, 184, 184),
    input_bg: rgb(214, 214, 214),
    hover: rgb(198, 198, 198),
    active_tint: rgba(0, 102, 204, 0.20),
    row_selected: rgb(212, 212, 212),
    histogram_bg: rgb(224, 224, 224),
    border: rgb(158, 158, 158),
    border_strong: rgb(140, 140, 140),
    text: rgb(20, 20, 20),
    text_secondary: rgb(52, 52, 52),
    text_muted: rgb(88, 88, 88),
    accent: rgb(0, 96, 204),
    accent_hover: rgb(0, 76, 170),
    success: rgb(5, 130, 88),
    success_tint: rgba(5, 130, 88, 0.14),
    warn: rgb(180, 110, 10),
    danger: rgb(198, 40, 48),
    shadow: rgba(0, 0, 0, 0.28),
};

// PhotoCraft `Palette::ProLight` (#F0F0F0 panels, light-gray stage)
pub const PRO_LIGHT: StudioTheme = StudioTheme {
    dark: false,
    stage_bg: rgb(214, 214, 214),
    dock_bg: rgb(226, 226, 226),
    tab_strip: rgb(226, 226, 226),
    panel_bg: rgb(240, 240, 240),
    bar_bg: rgb(240, 240, 240),
    card_bg: rgb(240, 240, 240),
    input_bg: rgb(255, 255, 255),
    hover: rgb(226, 226, 226),
    active_tint: rgba(16, 98, 196, 0.16),
    row_selected: rgb(204, 204, 204),
    histogram_bg: rgb(255, 255, 255),
    border: rgb(214, 214, 214),
    border_strong: rgb(186, 186, 186),
    text: rgb(20, 20, 20),
    text_secondary: rgb(64, 64, 64),
    text_muted: rgb(112, 112, 112),
    accent: rgb(16, 98, 196),
    accent_hover: rgb(12, 78, 162),
    success: rgb(5, 140, 96),
    success_tint: rgba(5, 140, 96, 0.12),
    warn: rgb(196, 120, 12),
    danger: rgb(210, 38, 42),
    shadow: rgba(0, 0, 0, 0.20),
};

#[allow(dead_code)]
pub const DARK: StudioTheme = PRO_DARK;
#[allow(dead_code)]
pub const LIGHT: StudioTheme = PRO_LIGHT;

pub const TY_TINY: TextStyle = TextStyle::new(10.0, 500.0);
pub const TY_MICRO: TextStyle = TextStyle::new(11.0, 500.0);
pub const TY_UI: TextStyle = TextStyle::new(12.0, 450.0);
pub const TY_UI_SEMI: TextStyle = TextStyle::new(12.0, 600.0);
pub const TY_TITLE: TextStyle = TextStyle::new(14.0, 600.0);
pub const TY_MONO: TextStyle = TextStyle::new(11.0, 500.0).mono();

// Crisp 24x24 Lucide-style stroke SVG icons
macro_rules! ic {
    ($name:expr, $body:expr) => {
        Icon { name: $name, view: 24.0, body: $body }
    };
}

pub static IC_MOVE: Icon = ic!("rc-move", r#"<path d="m5 9-3 3 3 3m4-10 3-3 3 3m0 14-3 3-3-3m10-10 3 3-3 3M2 12h20M12 2v20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_MARQUEE: Icon = ic!("rc-marquee", r#"<rect x="3" y="5" width="18" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="3 3"/>"#);
pub static IC_ELLIPSE_SEL: Icon = ic!("rc-ellipse-sel", r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="3 3"/>"#);
pub static IC_WAND: Icon = ic!("rc-wand", r#"<path d="m15 4-1 1m5 3-1 1M3 21 15 9m-1-3 4 4M9 3v2M5 7h2m12 8v2m-2 0h4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_CROP: Icon = ic!("rc-crop", r#"<path d="M6 2v14a2 2 0 0 0 2 2h14M18 22V8a2 2 0 0 0-2-2H2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_EYEDROP: Icon = ic!("rc-eyedrop", r#"<path d="m2 22 1-1h3l9-9M3 21v-3l9-9m3-3 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_BRUSH: Icon = ic!("rc-brush", r#"<path d="m9.06 11.9 8.07-8.06a2.85 2.85 0 1 1 4.03 4.03l-8.06 8.08M7.07 14.94c-1.66 0-3 1.35-3 3.02 0 1.33-2.5 1.52-2 2.02 1.08 1.1 2.49 2.02 4 2.02 2.2 0 4-1.8 4-4.04a3.01 3.01 0 0 0-3-3.02z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_PENCIL: Icon = ic!("rc-pencil", r#"<path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="m15 5 4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_ERASER: Icon = ic!("rc-eraser", r#"<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21M22 21H7m-2-10 9 9" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_DODGE: Icon = ic!("rc-dodge", r#"<circle cx="12" cy="12" r="4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M4.93 19.07l1.41-1.41m11.32-11.32 1.41-1.41" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_BURN: Icon = ic!("rc-burn", r#"<path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_BUCKET: Icon = ic!("rc-bucket", r#"<path d="m19 11-8-8-8.6 8.6a2 2 0 0 0 0 2.8l5.2 5.2c.8.8 2 .8 2.8 0L19 11ZM5 2l5 5M2 13h15m5 7a2 2 0 1 1-4 0c0-1.6 1.7-2.4 2-4 .3 1.6 2 2.4 2 4Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_GRADIENT: Icon = ic!("rc-gradient", r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8 4v16m4-16v16m4-16v16" fill="none" stroke="currentColor" stroke-width="1.6"/>"#);
pub static IC_SHAPE: Icon = ic!("rc-shape", r#"<rect x="3" y="3" width="10" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="15" cy="15" r="6" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
pub static IC_TYPE: Icon = ic!("rc-type", r#"<path d="M4 7V4h16v3M9 20h6M12 4v16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_HAND: Icon = ic!("rc-hand", r#"<path d="M18 11V6a2 2 0 0 0-4 0m0 4V4a2 2 0 0 0-4 0v2m0 4.5V6a2 2 0 0 0-4 0v8m12-6a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_ZOOM: Icon = ic!("rc-zoom", r#"<circle cx="11" cy="11" r="8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="m21 21-4.3-4.3M11 8v6M8 11h6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_UNDO: Icon = ic!("rc-undo", r#"<path d="M3 7v6h6m12 4a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_REDO: Icon = ic!("rc-redo", r#"<path d="M21 7v6h-6M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3l3 2.7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_EYE: Icon = ic!("rc-eye", r#"<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
pub static IC_EYE_OFF: Icon = ic!("rc-eye-off", r#"<path d="M9.88 9.88a3 3 0 1 0 4.24 4.24M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68M6.61 6.61A13.526 13.526 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61M2 2l20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_PLUS: Icon = ic!("rc-plus", r#"<path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
pub static IC_TRASH: Icon = ic!("rc-trash", r#"<path d="M3 6h18m-2 0v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6m3 0V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_COPY: Icon = ic!("rc-copy", r#"<rect width="14" height="14" x="8" y="8" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_FOLDER: Icon = ic!("rc-folder", r#"<path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.93a2 2 0 0 1-1.66-.9l-.82-1.2A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
pub static IC_LAYERS: Icon = ic!("rc-layers", r#"<path d="m12 2-10 5 10 5 10-5-10-5ZM2 17l10 5 10-5M2 12l10 5 10-5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_MASK: Icon = ic!("rc-mask", r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="12" r="4" fill="currentColor"/>"#);
pub static IC_SEARCH: Icon = ic!("rc-search", r#"<circle cx="11" cy="11" r="8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="m21 21-4.3-4.3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_SUN: Icon = ic!("rc-sun", r#"<circle cx="12" cy="12" r="4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 2v2m0 16v2M4.9 4.9l1.4 1.4m11.4 11.4 1.4 1.4M2 12h2m16 0h2M4.9 19.1l1.4-1.4m11.4-11.4 1.4-1.4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
pub static IC_MOON: Icon = ic!("rc-moon", r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_SHIELD: Icon = ic!("rc-shield", r#"<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><path d="m9 12 2 2 4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_EXPORT: Icon = ic!("rc-export", r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4m14-7-5-5-5 5m5-5v12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_CLOSE: Icon = ic!("rc-close", r#"<path d="M18 6 6 18M6 6l12 12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
pub static IC_UP: Icon = ic!("rc-up", r#"<path d="m18 15-6-6-6 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_DOWN: Icon = ic!("rc-down", r#"<path d="m6 9 6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_SWAP: Icon = ic!("rc-swap", r#"<path d="M8 3 4 7l4 4M4 7h16m-4 14 4-4-4-4m4 4H4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_SPARKLES: Icon = ic!("rc-sparkles", r#"<path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_MERGE: Icon = ic!("rc-merge", r#"<path d="m8 6 4 4 4-4m-4 4v11M5 17h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_LASSO: Icon = ic!("rc-lasso", r#"<path d="M7 22a5 5 0 0 1-2-4c0-3.5 3-6 7-6s8 2 8 5-3 5-7 5-5-1-6-3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><ellipse cx="12" cy="9" rx="8" ry="5" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
pub static IC_STAMP: Icon = ic!("rc-stamp", r#"<path d="M5 20h14M6 16h12a1 1 0 0 0 1-1v-2a2 2 0 0 0-2-2h-2l.5-4a3.5 3.5 0 1 0-7 0L9 11H7a2 2 0 0 0-2 2v2a1 1 0 0 0 1 1Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_MAGIC_ERASE: Icon = ic!("rc-magic-erase", r#"<path d="m7 21-4.3-4.3 9.6-9.6 5.6 5.6L9.5 21H7ZM19 4v3m-1.5-1.5h3M5 4v2M4 5h2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_BLUR: Icon = ic!("rc-blur", r#"<path d="M12 2.7s6 6.8 6 11.3a6 6 0 0 1-12 0c0-4.5 6-11.3 6-11.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_SHARPEN: Icon = ic!("rc-sharpen", r#"<path d="M12 3 4 20h16L12 3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_SMUDGE: Icon = ic!("rc-smudge", r#"<path d="M12 11V4a2 2 0 1 1 4 0v8l3 2c1 1 1 3 0 4l-3 3H9l-3-5 3-1v-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_SPONGE: Icon = ic!("rc-sponge", r#"<rect x="4" y="6" width="16" height="12" rx="4" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="9" cy="11" r="1" fill="currentColor"/><circle cx="14" cy="10" r="1" fill="currentColor"/><circle cx="12" cy="14" r="1" fill="currentColor"/>"#);
pub static IC_PEN: Icon = ic!("rc-pen", r#"<path d="m12 19 7-7 3 3-7 7-3-3ZM18 13l-1.5-7.5L2 2l3.5 14.5L13 18l5-5ZM2 2l7.586 7.586" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><circle cx="11" cy="11" r="2" fill="none" stroke="currentColor" stroke-width="1.6"/>"#);
pub static IC_RULER: Icon = ic!("rc-ruler", r#"<path d="M21 7 7 21 3 17 17 3l4 4ZM14 6l2 2M11 9l2 2M8 12l2 2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_QUICK_MASK: Icon = ic!("rc-qmask", r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="12" r="4.5" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
pub static IC_SPOT_HEAL: Icon = ic!("rc-spot-heal", r#"<path d="m10.5 20.5 10-10a4.95 4.95 0 1 0-7-7l-10 10a4.95 4.95 0 1 0 7 7ZM8.5 8.5l7 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="12" r="1" fill="currentColor"/>"#);
pub static IC_HEAL: Icon = ic!("rc-heal", r#"<path d="m10 14-6 6M14.5 3.5l6 6L10 20l-6-6L14.5 3.5ZM10 9l1 1m3-1 1 1m-5 3 1 1" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_PATCH: Icon = ic!("rc-patch", r#"<rect x="4" y="4" width="16" height="16" rx="3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="3 2"/><path d="m9 15 6-6m-6 0 6 6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
pub static IC_RED_EYE: Icon = ic!("rc-red-eye", r#"<path d="M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12Z" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="12" r="2.8" fill="currentColor"/>"#);
pub static IC_MIXER: Icon = ic!("rc-mixer", r#"<path d="M12 2C7.6 6.4 5 9.8 5 13a7 7 0 1 0 14 0c0-3.2-2.6-6.6-7-11Z" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8.5 15c1.5 1.5 4.5 1.5 6.5 0" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#);
pub static IC_ART_HIST: Icon = ic!("rc-art-hist", r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5m4 1v4l2.5 1.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
pub static IC_COL_REPLACE: Icon = ic!("rc-col-rep", r#"<circle cx="9" cy="12" r="5" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="15" cy="12" r="5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="2 2"/>"#);
pub static IC_MAG_LASSO: Icon = ic!("rc-mag-lasso", r#"<path d="M6 12a6 6 0 1 1 12 0v4h-3v-4a3 3 0 1 0-6 0v4H6v-4Zm0 4h3v3H6v-3Zm9 0h3v3h-3v-3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
pub static IC_TRANSFORM: Icon = ic!("rc-transform", r#"<rect x="6" y="6" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.7"/><rect x="3" y="3" width="4" height="4" fill="currentColor"/><rect x="17" y="3" width="4" height="4" fill="currentColor"/><rect x="3" y="17" width="4" height="4" fill="currentColor"/><rect x="17" y="17" width="4" height="4" fill="currentColor"/>"#);

pub const PRO_SWATCHES: &[(u8, u8, u8)] = &[
    (248, 250, 252), (148, 163, 184), (71, 85, 105), (15, 23, 42), (0, 0, 0), (239, 68, 68),
    (249, 115, 22), (245, 158, 11), (253, 224, 71), (132, 204, 22), (34, 197, 94), (16, 185, 129),
    (20, 184, 166), (56, 189, 248), (59, 130, 246), (99, 102, 241), (168, 85, 247), (236, 72, 153),
];
