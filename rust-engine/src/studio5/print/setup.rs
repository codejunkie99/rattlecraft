//! The page setup and the output options, their JSON form and their parameter descriptions.
//!
//! The parameter descriptions are made from a default [`PageSetup`] value, so the default
//! values that the UI shows are always the values that a command uses.

use serde_json::{Map, Value, json};

use super::super::params::{ParamKind, ParamSpec, Params, Unit, parse_color};
use super::paper::{self, LengthUnit, PAPER_KEYS, Paper, keyed_enum};
use super::shape::Edges;

/// The largest side of a page in points: 200 inches x the largest user unit of PDF.
pub const MAX_PAGE_PT: f64 = 14400.0 * 75.0;
/// The largest number that a length parameter accepts, in each unit.
const MAX_LENGTH: f32 = 1_000_000.0;
/// White means that the paper stays free, because a printer has no white ink.
pub const NO_BACKGROUND: [u8; 3] = [255; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaperSize {
    Named(&'static Paper),
    /// The size in `PageSetup::custom`.
    Custom,
    /// The print size of the image.
    Image,
}

impl PaperSize {
    pub fn key(self) -> &'static str {
        match self {
            PaperSize::Named(p) => p.key,
            PaperSize::Custom => "custom",
            PaperSize::Image => "image",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "custom" => Some(PaperSize::Custom),
            "image" => Some(PaperSize::Image),
            _ => paper::find(key).map(PaperSize::Named),
        }
    }
}

keyed_enum!(
    Orientation { Portrait = "portrait", Landscape = "landscape", Auto = "auto" }
);

keyed_enum!(
    /// What the paper size describes.
    PageBox {
        /// The sheet in the printer. The marks use the free area around the image.
        Sheet = "sheet",
        /// The finished page after the cut. The sheet becomes larger for the bleed and the marks.
        Trim = "trim",
    }
);

keyed_enum!(
    /// The part of the document that goes on the paper.
    PrintArea { Document = "document", Selection = "selection" }
);

keyed_enum!(
    Position { Center = "center", Custom = "custom" }
);

keyed_enum!(
    ScaleMode {
        /// The print size of the document. A larger image becomes smaller to fit the page.
        ShrinkToFit = "shrinkToFit",
        /// The print size of the document: pixels divided by the resolution.
        PrintSize = "printSize",
        /// The print size multiplied by `scale`.
        Percent = "percent",
        /// The largest size that fits in the margins.
        Fit = "fit",
        /// Covers the area in the margins. The rest of the image is cut off.
        Fill = "fill",
        /// The size in `printWidth` and `printHeight`.
        Size = "size",
        /// Only for tiles: the poster is `pagesWide` pages wide.
        PagesWide = "pagesWide",
    }
);

keyed_enum!(
    ColorChoice {
        /// Gray for a grayscale document, CMYK for a CMYK document, else the document profile.
        Auto = "auto",
        /// RGB with an embedded ICC profile.
        Profile = "profile",
        /// RGB without a profile (`DeviceRGB`).
        Rgb = "rgb",
        Cmyk = "cmyk",
        Gray = "gray",
    }
);

keyed_enum!(
    Compression {
        /// Lossless.
        Flate = "flate",
        Jpeg = "jpeg",
    }
);

keyed_enum!(
    Depth {
        /// 16 bits for documents with more than 8 bits per channel.
        Auto = "auto",
        Eight = "8",
        Sixteen = "16",
    }
);

keyed_enum!(
    Transparency {
        /// Blends transparent pixels with the paper or with the background color.
        Flatten = "flatten",
        SoftMask = "softMask",
    }
);

/// The layout of the printed page. All lengths are points.
#[derive(Clone, Debug, PartialEq)]
pub struct PageSetup {
    /// The unit of the lengths in parameters and results.
    pub units: LengthUnit,
    pub paper: PaperSize,
    pub custom: (f64, f64),
    pub orientation: Orientation,
    pub page_box: PageBox,
    pub margins: Edges,
    pub area: PrintArea,
    pub position: Position,
    /// Top left corner of the image from the top left corner of the page.
    pub x: f64,
    pub y: f64,
    pub scale_mode: ScaleMode,
    pub scale: f64,
    /// Size for `ScaleMode::Size`. Zero means: calculate this side from the other side.
    pub print_w: f64,
    pub print_h: f64,
    pub pages_wide: u32,
    /// The part of the image outside the cut line, at each side.
    pub bleed: f64,
    pub registration_marks: bool,
    pub corner_marks: bool,
    pub center_marks: bool,
    pub color_bars: bool,
    pub labels: bool,
    pub description: bool,
    pub description_text: String,
    /// Distance between the bleed and the start of the marks.
    pub mark_offset: f64,
    pub background: [u8; 3],
    pub border: f64,
    pub border_color: [u8; 3],
    pub emulsion_down: bool,
    pub negative: bool,
    /// The part that two neighbor tiles share.
    pub overlap: f64,
}

impl Default for PageSetup {
    fn default() -> Self {
        Self {
            units: LengthUnit::In,
            paper: PaperSize::Named(&paper::PAPERS[0]),
            custom: (612.0, 792.0),
            orientation: Orientation::Portrait,
            page_box: PageBox::Sheet,
            margins: Edges::all(36.0),
            area: PrintArea::Document,
            position: Position::Center,
            x: 36.0,
            y: 36.0,
            scale_mode: ScaleMode::ShrinkToFit,
            scale: 100.0,
            print_w: 0.0,
            print_h: 0.0,
            pages_wide: 2,
            bleed: 0.0,
            registration_marks: false,
            corner_marks: false,
            center_marks: false,
            color_bars: false,
            labels: false,
            description: false,
            description_text: String::new(),
            mark_offset: 7.2,
            background: NO_BACKGROUND,
            border: 0.0,
            border_color: [0; 3],
            emulsion_down: false,
            negative: false,
            overlap: 36.0,
        }
    }
}

impl PageSetup {
    /// The setup for a file export: the page has the size of the image.
    pub fn for_export() -> Self {
        Self { paper: PaperSize::Image, margins: Edges::default(), scale_mode: ScaleMode::PrintSize, ..Self::default() }
    }

    /// The setup for a poster on many pages.
    pub fn for_tiles() -> Self {
        Self { scale_mode: ScaleMode::PrintSize, orientation: Orientation::Auto, corner_marks: true, labels: true, ..Self::default() }
    }

    /// The setup for several copies on one page. The margins of a Letter page leave the
    /// free area of 8 x 10 inches that the usual photo sizes need.
    pub fn for_package() -> Self {
        Self { margins: Edges { top: 36.0, right: 18.0, bottom: 36.0, left: 18.0 }, corner_marks: true, ..Self::default() }
    }

    pub fn has_marks(&self) -> bool {
        self.registration_marks || self.corner_marks || self.center_marks || self.color_bars || self.labels || self.description
    }

    /// Changes the fields that `params` contains. Lengths use the unit in `params`, or the
    /// unit of this setup. Call [`check`] before to check the types and the ranges.
    pub fn merge(&mut self, params: &Value) -> Result<(), String> {
        let r = Reader(Params(params));
        r.keyed("units", &mut self.units, LengthUnit::from_key)?;
        r.keyed("paper", &mut self.paper, PaperSize::from_key)?;
        r.keyed("orientation", &mut self.orientation, Orientation::from_key)?;
        r.keyed("pageBox", &mut self.page_box, PageBox::from_key)?;
        r.keyed("area", &mut self.area, PrintArea::from_key)?;
        r.keyed("position", &mut self.position, Position::from_key)?;
        r.keyed("scaleMode", &mut self.scale_mode, ScaleMode::from_key)?;
        let u = self.units.points();
        r.number("paperWidth", u, &mut self.custom.0)?;
        r.number("paperHeight", u, &mut self.custom.1)?;
        r.number("marginTop", u, &mut self.margins.top)?;
        r.number("marginRight", u, &mut self.margins.right)?;
        r.number("marginBottom", u, &mut self.margins.bottom)?;
        r.number("marginLeft", u, &mut self.margins.left)?;
        r.number("x", u, &mut self.x)?;
        r.number("y", u, &mut self.y)?;
        r.number("scale", 1.0, &mut self.scale)?;
        r.number("printWidth", u, &mut self.print_w)?;
        r.number("printHeight", u, &mut self.print_h)?;
        r.number("bleed", u, &mut self.bleed)?;
        r.number("markOffset", u, &mut self.mark_offset)?;
        r.number("borderWidth", u, &mut self.border)?;
        r.number("overlap", u, &mut self.overlap)?;
        self.pages_wide = Params(params).u32("pagesWide", self.pages_wide, 1..=100)?;
        r.flag("registrationMarks", &mut self.registration_marks)?;
        r.flag("cornerCropMarks", &mut self.corner_marks)?;
        r.flag("centerCropMarks", &mut self.center_marks)?;
        r.flag("colorBars", &mut self.color_bars)?;
        r.flag("labels", &mut self.labels)?;
        r.flag("description", &mut self.description)?;
        r.flag("emulsionDown", &mut self.emulsion_down)?;
        r.flag("negative", &mut self.negative)?;
        r.color("background", &mut self.background)?;
        r.color("borderColor", &mut self.border_color)?;
        if let Some(t) = Params(params).str("descriptionText")? {
            self.description_text = t.to_string();
        }
        Ok(())
    }

    /// The setup with the parameter names and in the unit of the setup.
    pub fn to_json(&self) -> Value {
        let len = |pt: f64| json!(round6(self.units.from_pt(pt)));
        json!({
            "units": self.units.key(),
            "paper": self.paper.key(),
            "paperWidth": len(self.custom.0),
            "paperHeight": len(self.custom.1),
            "orientation": self.orientation.key(),
            "pageBox": self.page_box.key(),
            "marginTop": len(self.margins.top),
            "marginRight": len(self.margins.right),
            "marginBottom": len(self.margins.bottom),
            "marginLeft": len(self.margins.left),
            "area": self.area.key(),
            "position": self.position.key(),
            "x": len(self.x),
            "y": len(self.y),
            "scaleMode": self.scale_mode.key(),
            "scale": round6(self.scale),
            "printWidth": len(self.print_w),
            "printHeight": len(self.print_h),
            "bleed": len(self.bleed),
            "registrationMarks": self.registration_marks,
            "cornerCropMarks": self.corner_marks,
            "centerCropMarks": self.center_marks,
            "colorBars": self.color_bars,
            "labels": self.labels,
            "description": self.description,
            "descriptionText": self.description_text,
            "markOffset": len(self.mark_offset),
            "background": self.background,
            "borderWidth": len(self.border),
            "borderColor": self.border_color,
            "emulsionDown": self.emulsion_down,
            "negative": self.negative,
        })
    }

    /// The parameters of a page with one image. The defaults come from this setup.
    pub fn specs(&self) -> Vec<ParamSpec> {
        const SCALES: &[&str] = ScaleMode::KEYS.split_at(6).0;
        let mut v = self.paper_specs();
        v.extend([
            ParamSpec::choice("area", "Print", PrintArea::KEYS, self.area as usize),
            ParamSpec::choice("position", "Position", Position::KEYS, self.position as usize),
            self.length("x", "Left", self.x, true),
            self.length("y", "Top", self.y, true),
            ParamSpec::choice("scaleMode", "Scale", SCALES, self.scale_mode as usize),
            ParamSpec::float("scale", "Scale", Unit::Percent, 0.1, 100_000.0, self.scale as f32),
            self.length("printWidth", "Print width (0 = automatic)", self.print_w, false),
            self.length("printHeight", "Print height (0 = automatic)", self.print_h, false),
        ]);
        v.extend(self.mark_specs());
        v.extend([
            ParamSpec::bool("emulsionDown", "Emulsion down", self.emulsion_down),
            ParamSpec::bool("negative", "Negative", self.negative),
        ]);
        v
    }

    /// The parameters of a poster on many pages.
    pub fn tile_specs(&self) -> Vec<ParamSpec> {
        const SCALES: &[&str] = &["printSize", "percent", "size", "pagesWide"];
        let scale = SCALES.iter().position(|k| *k == self.scale_mode.key()).unwrap_or(0);
        let mut v = self.paper_specs();
        v.retain(|s| s.key != "pageBox");
        v.extend([
            ParamSpec::choice("area", "Print", PrintArea::KEYS, self.area as usize),
            ParamSpec::choice("scaleMode", "Poster size", SCALES, scale),
            ParamSpec::float("scale", "Scale", Unit::Percent, 0.1, 100_000.0, self.scale as f32),
            self.length("printWidth", "Poster width (0 = automatic)", self.print_w, false),
            self.length("printHeight", "Poster height (0 = automatic)", self.print_h, false),
            ParamSpec::int("pagesWide", "Pages across", Unit::None, 1, 100, self.pages_wide as i32),
            self.length("overlap", "Overlap", self.overlap, false),
        ]);
        v.extend(self.mark_specs().into_iter().filter(|s| s.key != "bleed"));
        v
    }

    fn length(&self, key: &'static str, label: &'static str, pt: f64, signed: bool) -> ParamSpec {
        let default = self.units.from_pt(pt) as f32;
        ParamSpec::float(key, label, Unit::None, if signed { -MAX_LENGTH } else { 0.0 }, MAX_LENGTH, default)
    }

    pub fn paper_specs(&self) -> Vec<ParamSpec> {
        let paper = PAPER_KEYS.iter().position(|k| *k == self.paper.key()).unwrap_or(0);
        vec![
            ParamSpec::choice("units", "Units", LengthUnit::KEYS, self.units as usize),
            ParamSpec::choice("paper", "Paper size", PAPER_KEYS, paper),
            self.length("paperWidth", "Custom paper width", self.custom.0, false),
            self.length("paperHeight", "Custom paper height", self.custom.1, false),
            ParamSpec::choice("orientation", "Orientation", Orientation::KEYS, self.orientation as usize),
            ParamSpec::choice("pageBox", "Paper size is the", PageBox::KEYS, self.page_box as usize),
            self.length("marginTop", "Top margin", self.margins.top, false),
            self.length("marginRight", "Right margin", self.margins.right, false),
            self.length("marginBottom", "Bottom margin", self.margins.bottom, false),
            self.length("marginLeft", "Left margin", self.margins.left, false),
        ]
    }

    fn mark_specs(&self) -> Vec<ParamSpec> {
        vec![
            self.length("bleed", "Bleed", self.bleed, false),
            ParamSpec::bool("cornerCropMarks", "Corner crop marks", self.corner_marks),
            ParamSpec::bool("centerCropMarks", "Center crop marks", self.center_marks),
            ParamSpec::bool("registrationMarks", "Registration marks", self.registration_marks),
            ParamSpec::bool("colorBars", "Color bars", self.color_bars),
            ParamSpec::bool("labels", "Labels", self.labels),
            ParamSpec::bool("description", "Description", self.description),
            ParamSpec::text("descriptionText", "Description text", ""),
            self.length("markOffset", "Distance of the marks", self.mark_offset, false),
            ParamSpec::color("background", "Background", self.background),
            self.length("borderWidth", "Border width", self.border, false),
            ParamSpec::color("borderColor", "Border color", self.border_color),
        ]
    }
}

/// How the pixels and the metadata go into the PDF file.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputOptions {
    pub color: ColorChoice,
    pub compression: Compression,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    pub depth: Depth,
    pub transparency: Transparency,
    /// The largest resolution on the paper. Zero keeps all pixels.
    pub max_ppi: f64,
    /// Embeds the press profile as the output intent of a CMYK file.
    pub output_intent: bool,
    /// Names of saved alpha channels that print as spot colors.
    pub spot_channels: Vec<String>,
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
}

impl Default for OutputOptions {
    fn default() -> Self {
        Self {
            color: ColorChoice::Auto,
            compression: Compression::Flate,
            quality: 90,
            depth: Depth::Auto,
            transparency: Transparency::Flatten,
            max_ppi: 0.0,
            output_intent: true,
            spot_channels: Vec::new(),
            title: String::new(),
            author: String::new(),
            subject: String::new(),
            keywords: String::new(),
        }
    }
}

impl OutputOptions {
    pub fn merge(&mut self, params: &Value) -> Result<(), String> {
        let (r, p) = (Reader(Params(params)), Params(params));
        r.keyed("colorSpace", &mut self.color, ColorChoice::from_key)?;
        r.keyed("compression", &mut self.compression, Compression::from_key)?;
        r.keyed("bitDepth", &mut self.depth, Depth::from_key)?;
        r.keyed("transparency", &mut self.transparency, Transparency::from_key)?;
        self.quality = p.u32("quality", self.quality as u32, 1..=100)? as u8;
        r.number("maxPpi", 1.0, &mut self.max_ppi)?;
        r.flag("outputIntent", &mut self.output_intent)?;
        if let Some(names) = name_list(p, "spotChannels")? {
            self.spot_channels = names;
        }
        for (key, field) in [
            ("title", &mut self.title),
            ("author", &mut self.author),
            ("subject", &mut self.subject),
            ("keywords", &mut self.keywords),
        ] {
            if let Some(t) = p.str(key)? {
                *field = t.to_string();
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> Value {
        json!({
            "colorSpace": self.color.key(),
            "compression": self.compression.key(),
            "quality": self.quality,
            "bitDepth": self.depth.key(),
            "transparency": self.transparency.key(),
            "maxPpi": round6(self.max_ppi),
            "outputIntent": self.output_intent,
            "spotChannels": self.spot_channels,
            "title": self.title,
            "author": self.author,
            "subject": self.subject,
            "keywords": self.keywords,
        })
    }

    pub fn specs(&self) -> Vec<ParamSpec> {
        vec![
            ParamSpec::choice("colorSpace", "Color", ColorChoice::KEYS, self.color as usize),
            ParamSpec::choice("bitDepth", "Bits per channel", Depth::KEYS, self.depth as usize),
            ParamSpec::choice("transparency", "Transparency", Transparency::KEYS, self.transparency as usize),
            ParamSpec::choice("compression", "Compression", Compression::KEYS, self.compression as usize),
            ParamSpec::int("quality", "JPEG quality", Unit::None, 1, 100, self.quality as i32),
            ParamSpec::float("maxPpi", "Largest resolution (0 = keep)", Unit::None, 0.0, 10_000.0, self.max_ppi as f32),
            ParamSpec::bool("outputIntent", "Include the press profile", self.output_intent),
            ParamSpec::text("spotChannels", "Spot channels", ""),
            ParamSpec::text("title", "Title", ""),
            ParamSpec::text("author", "Author", ""),
            ParamSpec::text("subject", "Subject", ""),
            ParamSpec::text("keywords", "Keywords", ""),
        ]
    }
}

/// Reads a list of names: a JSON array of strings, or one text with commas.
pub fn name_list(p: Params, key: &str) -> Result<Option<Vec<String>>, String> {
    let Some(v) = p.get(key) else { return Ok(None) };
    let wrong = || format!("`{key}` must be a list of names");
    let names: Vec<String> = match v {
        Value::String(s) => s.split(',').map(|t| t.trim().to_string()).collect(),
        Value::Array(a) => a.iter().map(|t| t.as_str().map(|t| t.trim().to_string())).collect::<Option<_>>().ok_or_else(wrong)?,
        _ => return Err(wrong()),
    };
    Ok(Some(names.into_iter().filter(|n| !n.is_empty()).collect()))
}

fn round6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}

struct Reader<'a>(Params<'a>);

impl Reader<'_> {
    fn number(&self, key: &str, factor: f64, out: &mut f64) -> Result<(), String> {
        if let Some(v) = self.0.get(key) {
            let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| format!("`{key}` must be a number"))?;
            *out = n * factor;
        }
        Ok(())
    }

    fn flag(&self, key: &str, out: &mut bool) -> Result<(), String> {
        *out = self.0.bool(key, *out)?;
        Ok(())
    }

    fn color(&self, key: &str, out: &mut [u8; 3]) -> Result<(), String> {
        if let Some(v) = self.0.get(key) {
            let c = parse_color(v).ok_or_else(|| format!("`{key}` must be a color such as \"#336699\" or [51, 102, 153]"))?;
            *out = [c.r, c.g, c.b];
        }
        Ok(())
    }

    fn keyed<T>(&self, key: &str, out: &mut T, parse: impl Fn(&str) -> Option<T>) -> Result<(), String> {
        if let Some(text) = self.0.str(key)? {
            *out = parse(text).ok_or_else(|| format!("`{key}` has the unknown value \"{text}\""))?;
        }
        Ok(())
    }
}

/// Checks the type and the range of each parameter against its description. Returns one
/// warning for each parameter that the command does not know, because a wrong name has no
/// other effect that a caller can see.
pub fn check(specs: &[ParamSpec], params: &Value) -> Result<Vec<String>, String> {
    let empty = Map::new();
    let map = match params {
        Value::Null => &empty,
        Value::Object(m) => m,
        _ => return Err("The parameters must be a JSON object".into()),
    };
    let p = Params(params);
    for s in specs {
        match s.kind {
            ParamKind::Int { min, max, default } => p.i32(s.key, default, min..=max).map(|_| ())?,
            ParamKind::Float { min, max, default } => p.f32(s.key, default, min..=max).map(|_| ())?,
            ParamKind::Bool { default } => p.bool(s.key, default).map(|_| ())?,
            ParamKind::Choice { options, .. } => {
                if let Some(t) = p.str(s.key)?
                    && !options.iter().any(|o| o.eq_ignore_ascii_case(t))
                {
                    return Err(format!("`{}` must be one of: {}", s.key, options.join(", ")));
                }
            }
            ParamKind::Color { .. } => {
                if let Some(v) = p.get(s.key)
                    && parse_color(v).is_none()
                {
                    return Err(format!("`{}` must be a color such as \"#336699\" or [51, 102, 153]", s.key));
                }
            }
            // A list of names is also valid as a JSON array. The command checks its items.
            ParamKind::Text { .. } if p.get(s.key).is_some_and(Value::is_array) => {}
            ParamKind::Text { .. } | ParamKind::File { .. } => p.str(s.key).map(|_| ())?,
        }
    }
    let known = |k: &str| specs.iter().any(|s| s.key == k);
    Ok(map.keys().filter(|k| !known(k)).map(|k| format!("The parameter `{k}` is not known")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_of_each_parameter_is_the_default_of_the_setup() {
        let defaults = |specs: &[ParamSpec]| -> Value {
            let all: Map<String, Value> = specs.iter().map(|s| (s.key.to_string(), s.default_json())).collect();
            assert_eq!(check(specs, &Value::Object(all.clone())), Ok(vec![]));
            Value::Object(all)
        };
        for (setup, specs) in [
            (PageSetup::default(), PageSetup::default().specs()),
            (PageSetup::for_export(), PageSetup::for_export().specs()),
            (PageSetup::for_tiles(), PageSetup::for_tiles().tile_specs()),
        ] {
            // The parameters replace each value of a different setup.
            let mut read = setup.clone();
            read.margins = Edges::all(1.0);
            read.mark_offset = 99.0;
            read.scale = 7.0;
            read.corner_marks = !setup.corner_marks;
            read.units = LengthUnit::Pica;
            read.merge(&defaults(&specs)).unwrap();
            assert_eq!(read, setup);
        }
        let out = OutputOptions::default();
        let mut read = OutputOptions { quality: 3, title: "x".into(), ..out.clone() };
        read.merge(&defaults(&out.specs())).unwrap();
        assert_eq!(read, out);
    }

    #[test]
    fn a_setup_survives_the_json_form_in_each_unit() {
        let mut s = PageSetup::default();
        s.merge(&json!({
            "units": "mm", "paper": "a3", "orientation": "landscape", "marginLeft": 12.5, "bleed": 3, "scaleMode": "size",
            "printWidth": 210, "position": "custom", "x": -4, "y": 7.25, "background": "#102030", "colorBars": true,
            "negative": true, "descriptionText": "Größe 5\nライン", "borderWidth": 0.5
        }))
        .unwrap();
        assert_eq!(s.paper.key(), "A3");
        assert!((s.bleed - 8.503937).abs() < 1e-6 && (s.x + 11.338583).abs() < 1e-6);
        for u in LengthUnit::ALL {
            s.units = *u;
            let mut back = PageSetup::default();
            assert!(check(&back.specs(), &s.to_json()).unwrap().is_empty());
            back.merge(&s.to_json()).unwrap();
            assert_eq!(back.paper, s.paper);
            assert_eq!(back.description_text, s.description_text);
            for (a, b) in [(back.margins.left, s.margins.left), (back.bleed, s.bleed), (back.x, s.x), (back.print_w, s.print_w)] {
                assert!((a - b).abs() < 1e-3, "{} {a} {b}", u.key());
            }
        }
    }

    #[test]
    fn a_length_uses_the_unit_of_the_call() {
        let mut s = PageSetup::default();
        s.merge(&json!({"marginTop": 1})).unwrap();
        assert_eq!(s.margins.top, 72.0);
        s.merge(&json!({"units": "pt", "marginTop": 10})).unwrap();
        assert_eq!((s.margins.top, s.margins.left), (10.0, 36.0), "other lengths keep their size");
    }

    #[test]
    fn wrong_values_give_an_error_that_names_the_parameter() {
        let specs = [PageSetup::default().specs(), OutputOptions::default().specs()].concat();
        for (bad, key) in [
            (json!({"paper": "A99"}), "paper"),
            (json!({"units": 3}), "units"),
            (json!({"marginTop": "x"}), "marginTop"),
            (json!({"marginTop": -1}), "marginTop"),
            (json!({"scale": 0}), "scale"),
            (json!({"scaleMode": "pagesWide"}), "scaleMode"),
            (json!({"negative": 1}), "negative"),
            (json!({"background": "#12"}), "background"),
            (json!({"quality": 0}), "quality"),
            (json!({"quality": 2.5}), "quality"),
            (json!({"descriptionText": 5}), "descriptionText"),
            (json!({"x": 1e30}), "x"),
        ] {
            let e = check(&specs, &bad).unwrap_err();
            assert!(e.contains(key), "{bad}: {e}");
        }
        assert!(check(&specs, &json!([1])).is_err());
        assert_eq!(check(&specs, &Value::Null), Ok(vec![]));
        assert_eq!(check(&specs, &json!({"margintop": 1})).unwrap().len(), 1);
        assert_eq!(check(&specs, &json!({"paper": "tabloid", "marginTop": null})), Ok(vec![]));
        let mut o = OutputOptions::default();
        assert!(o.merge(&json!({"spotChannels": [1]})).is_err());
        o.merge(&json!({"spotChannels": "Gold, , Varnish "})).unwrap();
        assert_eq!(o.spot_channels, ["Gold", "Varnish"]);
        o.merge(&json!({"spotChannels": ["Gold, matte"]})).unwrap();
        assert_eq!(o.spot_channels, ["Gold, matte"]);
    }
}
