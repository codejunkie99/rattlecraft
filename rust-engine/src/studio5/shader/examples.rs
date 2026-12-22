//! The example shaders. They are also the built-in presets.

pub struct Example {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub code: &'static str,
}

impl Example {
    /// The first comment of the text describes the shader.
    pub fn description(&self) -> &'static str {
        self.code.lines().next().and_then(|l| l.strip_prefix("//")).unwrap_or("").trim()
    }
}

macro_rules! examples {
    ($($id:literal, $name:literal, $category:literal;)+) => {
        pub const EXAMPLES: &[Example] = &[$(Example {
            id: $id,
            name: $name,
            category: $category,
            code: include_str!(concat!("../../../../examples/plugins/", $id, ".rcsl")),
        },)+];
    };
}

examples! {
    "bloom", "Bloom", "Light";
    "cartoon", "Cartoon", "Stylize";
    "chromatic-aberration", "Chromatic Aberration", "Lens";
    "color-grade", "Color Grade", "Color";
    "crt-screen", "CRT Screen", "Stylize";
    "dither", "Dither", "Print";
    "domain-warp", "Domain Warp", "Distort";
    "duotone", "Duotone", "Color";
    "edge-detection", "Edge Detection", "Stylize";
    "emboss", "Emboss", "Stylize";
    "film-grain", "Film Grain", "Film";
    "gaussian-blur", "Gaussian Blur", "Blur";
    "god-rays", "God Rays", "Light";
    "halftone", "Halftone", "Print";
    "kaleidoscope", "Kaleidoscope", "Distort";
    "lens-flare", "Lens Flare", "Light";
    "marble", "Marble", "Generate";
    "normal-map", "Normal Map", "3D";
    "pixel-sort", "Pixel Sort", "Stylize";
    "seamless-tile", "Seamless Tile", "Texture";
    "tilt-shift", "Tilt Shift", "Blur";
    "unsharp-mask", "Unsharp Mask", "Sharpen";
    "vignette", "Vignette", "Lens";
    "voronoi", "Voronoi", "Stylize";
    "water", "Water", "Distort";
    "wood", "Wood", "Generate";
}
