//! Embedded TrueType Type Layer rasterizer powered by `fontdue` and SIL OFL fonts
//! (Inter Regular / Medium / SemiBold + JetBrains Mono Regular).

use std::sync::OnceLock;

use fontdue::{Font, FontSettings};

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;

const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");
const JETBRAINS_MONO: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeFont {
    InterRegular,
    InterMedium,
    InterSemiBold,
    JetBrainsMono,
}

impl TypeFont {
    pub fn label(self) -> &'static str {
        match self {
            TypeFont::InterRegular => "Inter Regular",
            TypeFont::InterMedium => "Inter Medium",
            TypeFont::InterSemiBold => "Inter SemiBold",
            TypeFont::JetBrainsMono => "JetBrains Mono",
        }
    }

    pub fn from_key(k: &str) -> Self {
        match k {
            "medium" | "Inter Medium" => TypeFont::InterMedium,
            "semibold" | "bold" | "Inter SemiBold" => TypeFont::InterSemiBold,
            "mono" | "JetBrains Mono" => TypeFont::JetBrainsMono,
            _ => TypeFont::InterRegular,
        }
    }

    pub fn font_bytes(self) -> &'static [u8] {
        match self {
            TypeFont::InterRegular => INTER_REGULAR,
            TypeFont::InterMedium => INTER_MEDIUM,
            TypeFont::InterSemiBold => INTER_SEMIBOLD,
            TypeFont::JetBrainsMono => JETBRAINS_MONO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub struct TypeLayerSpec {
    pub text: String,
    pub font: TypeFont,
    pub size_px: f32,
    pub color: Rgba8,
    pub x: i32,
    pub y: i32,
    pub line_height: f32,
    pub tracking: f32,
    pub align: TextAlign,
}

impl Default for TypeLayerSpec {
    fn default() -> Self {
        Self {
            text: "Type here".into(),
            font: TypeFont::InterSemiBold,
            size_px: 48.0,
            color: Rgba8::white(),
            x: 80,
            y: 80,
            line_height: 1.2,
            tracking: 0.0,
            align: TextAlign::Left,
        }
    }
}

fn load_font(id: TypeFont) -> &'static Font {
    static F_REG: OnceLock<Font> = OnceLock::new();
    static F_MED: OnceLock<Font> = OnceLock::new();
    static F_SEMI: OnceLock<Font> = OnceLock::new();
    static F_MONO: OnceLock<Font> = OnceLock::new();
    let settings = FontSettings::default();
    match id {
        TypeFont::InterRegular => F_REG.get_or_init(|| Font::from_bytes(INTER_REGULAR, settings).expect("Inter Regular")),
        TypeFont::InterMedium => F_MED.get_or_init(|| Font::from_bytes(INTER_MEDIUM, settings).expect("Inter Medium")),
        TypeFont::InterSemiBold => F_SEMI.get_or_init(|| Font::from_bytes(INTER_SEMIBOLD, settings).expect("Inter SemiBold")),
        TypeFont::JetBrainsMono => F_MONO.get_or_init(|| Font::from_bytes(JETBRAINS_MONO, settings).expect("JetBrains Mono")),
    }
}

/// Rasterizes a live `TypeLayerSpec` directly onto an RGBA8 `Surface` with anti-aliased glyphs.
pub fn rasterize_type_layer(surf: &mut Surface, spec: &TypeLayerSpec) {
    let font = load_font(spec.font);
    let px = spec.size_px.clamp(6.0, 400.0);
    let line_step = (px * spec.line_height.clamp(0.8, 3.0)).round();
    let lines: Vec<&str> = spec.text.split('\n').collect();

    let mut line_widths = Vec::with_capacity(lines.len());
    let mut max_w = 0.0f32;
    for line in &lines {
        let mut w = 0.0f32;
        for ch in line.chars() {
            let m = font.metrics(ch, px);
            w += m.advance_width + spec.tracking;
        }
        line_widths.push(w);
        if w > max_w {
            max_w = w;
        }
    }

    let ascent = font
        .horizontal_line_metrics(px)
        .map_or(px * 0.8, |lm| lm.ascent);

    for (li, line) in lines.iter().enumerate() {
        let lw = line_widths[li];
        let mut cursor_x = match spec.align {
            TextAlign::Left => spec.x as f32,
            TextAlign::Center => spec.x as f32 - lw * 0.5,
            TextAlign::Right => spec.x as f32 - lw,
        };
        let baseline_y = spec.y as f32 + ascent + (li as f32) * line_step;
        for ch in line.chars() {
            let (metrics, bitmap) = font.rasterize(ch, px);
            let gx = cursor_x.round() as i32 + metrics.xmin;
            let gy = baseline_y.round() as i32 - metrics.height as i32 - metrics.ymin;
            for by in 0..metrics.height {
                let dy = gy + by as i32;
                if dy < 0 || dy >= surf.h as i32 {
                    continue;
                }
                for bx in 0..metrics.width {
                    let dx = gx + bx as i32;
                    if dx < 0 || dx >= surf.w as i32 {
                        continue;
                    }
                    let cov = bitmap[by * metrics.width + bx];
                    if cov > 0 {
                        surf.blend_pixel_over(dx as u32, dy as u32, spec.color, cov);
                    }
                }
            }
            cursor_x += metrics.advance_width + spec.tracking;
        }
    }
}
