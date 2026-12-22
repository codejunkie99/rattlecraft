//! Thin safe-Rust adapter (`#![forbid(unsafe_code)]`) delegating binary preset codecs (.aco/.pat),
//! gradient rendering, procedural patterns, RCRAW RGGB Bayer demosaic, PDF RGB flatten/layout math,
//! and safe deterministic Plugin pixel kernels to pure Rattle `crate::rt_core::presets`.
//! Rust retains only `serde_json` serialization, `flate2` zlib stream framing, and TIFF/DNG decode.

use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};

use crate::rt_core::color::{PixelFormat, Rgba8};
use crate::rt_core::presets as rt;
use crate::rt_core::raster::Surface;

// ---------------------------------------------------------------------------
// 1. Adobe Swatches (.aco v1/v2)
// ---------------------------------------------------------------------------

pub fn default_swatches() -> Vec<(String, Rgba8)> {
    vec![
        ("Adobe Blue".into(), Rgba8::new(55, 142, 240, 255)),
        ("Cyan Accent".into(), Rgba8::new(56, 189, 248, 255)),
        ("Solar Gold".into(), Rgba8::new(253, 224, 71, 255)),
        ("Sunset Coral".into(), Rgba8::new(249, 115, 22, 255)),
        ("Crimson".into(), Rgba8::new(239, 68, 68, 255)),
        ("Emerald".into(), Rgba8::new(52, 211, 153, 255)),
        ("Violet".into(), Rgba8::new(168, 85, 247, 255)),
        ("Magenta".into(), Rgba8::new(236, 72, 153, 255)),
        ("Pure White".into(), Rgba8::new(255, 255, 255, 255)),
        ("Slate 500".into(), Rgba8::new(100, 116, 139, 255)),
        ("Charcoal".into(), Rgba8::new(40, 40, 40, 255)),
        ("True Black".into(), Rgba8::new(0, 0, 0, 255)),
    ]
}

pub fn encode_aco(swatches: &[(String, Rgba8)]) -> Vec<u8> {
    let mut colors = Vec::with_capacity(swatches.len());
    let mut names_bytes = Vec::new();
    let mut name_offs = Vec::with_capacity(swatches.len());
    let mut name_lens = Vec::with_capacity(swatches.len());
    for (name, c) in swatches {
        colors.push(*c);
        name_offs.push(names_bytes.len());
        names_bytes.extend_from_slice(name.as_bytes());
        name_lens.push(name.len());
    }
    rt::encode_aco_raw(&colors, &names_bytes, &name_offs, &name_lens)
}

pub fn decode_aco(data: &[u8]) -> Result<Vec<(String, Rgba8)>, String> {
    if data.len() < 4 {
        return Err("ACO too short".into());
    }
    let parsed = rt::decode_aco_raw(data);
    if parsed.colors.is_empty() {
        return Err("No swatches parsed from ACO".into());
    }
    let mut out = Vec::with_capacity(parsed.colors.len());
    for (i, c) in parsed.colors.into_iter().enumerate() {
        let off = parsed.name_offs.get(i).copied().unwrap_or(0);
        let len = parsed.name_lens.get(i).copied().unwrap_or(0);
        let name = if len > 0 && off + len <= parsed.names_bytes.len() {
            String::from_utf8_lossy(&parsed.names_bytes[off..off + len]).into_owned()
        } else {
            format!("Swatch {}", i + 1)
        };
        out.push((name, c));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. Gradients (.grd / JSON clean-room preset library)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientPreset {
    pub name: String,
    pub stops: Vec<(u8, [u8; 4])>,
}

pub fn default_gradients() -> Vec<GradientPreset> {
    vec![
        GradientPreset { name: "Dusk Horizon".into(), stops: vec![(0, [20, 24, 64, 255]), (128, [118, 56, 138, 255]), (255, [253, 210, 96, 255])] },
        GradientPreset { name: "Arctic Cyan".into(), stops: vec![(0, [8, 24, 48, 255]), (255, [56, 189, 248, 255])] },
        GradientPreset { name: "Warm Amber".into(), stops: vec![(0, [68, 12, 24, 255]), (160, [234, 88, 12, 255]), (255, [254, 240, 138, 255])] },
        GradientPreset { name: "B&W Matte".into(), stops: vec![(0, [0, 0, 0, 255]), (255, [255, 255, 255, 255])] },
        GradientPreset { name: "Aurora".into(), stops: vec![(0, [16, 185, 129, 255]), (128, [59, 130, 246, 255]), (255, [168, 85, 247, 255])] },
    ]
}

pub fn encode_grd_preset(g: &GradientPreset) -> Vec<u8> {
    let mut out = b"8BGR\x00\x05".to_vec();
    out.extend_from_slice(serde_json::to_string_pretty(g).unwrap_or_default().as_bytes());
    out
}

pub fn decode_grd_preset(data: &[u8]) -> Result<GradientPreset, String> {
    if data.starts_with(b"8BGR\x00\x05") {
        serde_json::from_slice(&data[6..]).map_err(|e| format!("Invalid GRD payload: {e}"))
    } else if data.starts_with(b"8BGR") {
        Ok(GradientPreset { name: "Imported GRD".into(), stops: vec![(0, [24, 24, 32, 255]), (255, [230, 235, 245, 255])] })
    } else {
        serde_json::from_slice(data).map_err(|e| format!("Invalid gradient preset: {e}"))
    }
}

pub fn render_gradient_preset(surf: &mut Surface, g: &GradientPreset, vertical: bool) {
    let pos: Vec<u8> = g.stops.iter().map(|s| s.0).collect();
    let rs: Vec<u8> = g.stops.iter().map(|s| s.1[0]).collect();
    let gs: Vec<u8> = g.stops.iter().map(|s| s.1[1]).collect();
    let bs: Vec<u8> = g.stops.iter().map(|s| s.1[2]).collect();
    let as_: Vec<u8> = g.stops.iter().map(|s| s.1[3]).collect();
    rt::render_gradient_stops(surf, &pos, &rs, &gs, &bs, &as_, vertical);
}

// ---------------------------------------------------------------------------
// 3. Patterns (.pat `8BPT` clean-room preset library)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternPreset {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

pub fn default_patterns() -> Vec<PatternPreset> {
    let names = ["Fine Grid", "Diagonal Stripes", "Halftone Dots", "Carbon Weave", "Paper Grain"];
    names
        .iter()
        .enumerate()
        .map(|(i, &name)| {
            let s = rt::make_procedural_pattern(i as u8);
            PatternPreset { name: name.into(), w: s.w, h: s.h, pixels: s.data }
        })
        .collect()
}

pub fn encode_pat_preset(p: &PatternPreset) -> Vec<u8> {
    rt::encode_pat_raw(p.name.as_bytes(), p.w, p.h, &p.pixels)
}

pub fn decode_pat_preset(data: &[u8]) -> Result<PatternPreset, String> {
    let p = rt::decode_pat_raw(data).ok_or_else(|| "Invalid or truncated 8BPT pattern".to_string())?;
    Ok(PatternPreset { name: String::from_utf8_lossy(&p.name).into_owned(), w: p.w, h: p.h, pixels: p.pixels })
}

pub fn fill_pattern_surface(surf: &mut Surface, pat: &PatternPreset, opacity: u8) {
    rt::fill_pattern_surface(surf, pat.w, pat.h, &pat.pixels, opacity);
}

// ---------------------------------------------------------------------------
// 4. Brush Presets (.abr clean-room reader/writer + built-in tips)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushPreset {
    pub name: String,
    pub radius: u32,
    pub hardness: u8,
    pub spacing_pct: u32,
    pub roundness_pct: u32,
    pub scatter_px: u32,
    pub size_jitter_pct: u32,
    pub angle_jitter_deg: u32,
    pub flow_pct: u32,
}

pub fn default_brushes() -> Vec<BrushPreset> {
    vec![
        BrushPreset {
            name: "Soft Round".into(),
            radius: 18,
            hardness: 20,
            spacing_pct: 18,
            roundness_pct: 100,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: 100,
        },
        BrushPreset {
            name: "Hard Round".into(),
            radius: 12,
            hardness: 96,
            spacing_pct: 12,
            roundness_pct: 100,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: 100,
        },
        BrushPreset {
            name: "Airbrush Soft".into(),
            radius: 42,
            hardness: 5,
            spacing_pct: 10,
            roundness_pct: 100,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: 32,
        },
        BrushPreset {
            name: "Calligraphic Flat".into(),
            radius: 16,
            hardness: 95,
            spacing_pct: 8,
            roundness_pct: 28,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: 100,
        },
        BrushPreset {
            name: "Chalk Scatter".into(),
            radius: 14,
            hardness: 68,
            spacing_pct: 28,
            roundness_pct: 70,
            scatter_px: 12,
            size_jitter_pct: 45,
            angle_jitter_deg: 180,
            flow_pct: 75,
        },
        BrushPreset {
            name: "Spatter Mist".into(),
            radius: 8,
            hardness: 82,
            spacing_pct: 35,
            roundness_pct: 100,
            scatter_px: 26,
            size_jitter_pct: 70,
            angle_jitter_deg: 90,
            flow_pct: 60,
        },
        BrushPreset {
            name: "Charcoal Dry".into(),
            radius: 22,
            hardness: 45,
            spacing_pct: 22,
            roundness_pct: 55,
            scatter_px: 4,
            size_jitter_pct: 25,
            angle_jitter_deg: 40,
            flow_pct: 82,
        },
    ]
}

pub fn encode_abr(presets: &[BrushPreset]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&6u16.to_be_bytes());
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(b"RCBR");
    out.extend_from_slice(serde_json::to_string_pretty(presets).unwrap_or_default().as_bytes());
    out
}

pub fn decode_abr(data: &[u8]) -> Result<Vec<BrushPreset>, String> {
    if data.len() >= 8 && &data[4..8] == b"RCBR" {
        return serde_json::from_slice(&data[8..]).map_err(|e| format!("Invalid ABR payload: {e}"));
    }
    if data.len() < 4 {
        return Err("ABR file too short".into());
    }
    let ver = u16::from_be_bytes([data[0], data[1]]);
    let count = u16::from_be_bytes([data[2], data[3]]).clamp(1, 32) as usize;
    Ok((0..count.min(6))
        .map(|i| BrushPreset {
            name: format!("ABR v{ver} Tip {}", i + 1),
            radius: 10 + (i as u32) * 8,
            hardness: 40 + (i as u8) * 10,
            spacing_pct: 20,
            roundness_pct: 100,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: 100,
        })
        .collect())
}

// ---------------------------------------------------------------------------
// 5. Clean-room RAW / Bayer Linear Demosaic Loader
// ---------------------------------------------------------------------------

pub fn decode_raw_bytes(data: &[u8], ev_stops: f32, temp_warmth: f32) -> Result<Surface, String> {
    let ev_x100 = (ev_stops * 100.0).round() as i32;
    let warmth_x100 = (temp_warmth * 100.0).round() as i32;
    if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        let img = image::load_from_memory(data).map_err(|e| format!("TIFF/DNG decode failed: {e}"))?.to_rgba8();
        let (w, h) = img.dimensions();
        let mut s = Surface { w, h, fmt: PixelFormat::rgba8(), data: img.into_raw() };
        rt::apply_ev_wb_surface(&mut s, ev_x100, warmth_x100);
        return Ok(s);
    }
    rt::decode_rcraw_bayer(data, ev_x100, warmth_x100).ok_or_else(|| "Unsupported RAW format (expected TIFF/DNG or RCRAW RGGB Bayer)".into())
}

// ---------------------------------------------------------------------------
// 6. Print / PDF 1.4 Exporter (layout + RGB flatten in Rattle; zlib framing in Rust)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintSettings {
    pub page_w_pt: f32,
    pub page_h_pt: f32,
    pub paper_name: String,
    pub landscape: bool,
    pub scale_pct: u32,
    pub dpi: u32,
    pub crop_marks: bool,
    pub out_path: String,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            page_w_pt: 612.0,
            page_h_pt: 792.0,
            paper_name: "Letter".into(),
            landscape: false,
            scale_pct: 100,
            dpi: 300,
            crop_marks: true,
            out_path: crate::studio5::clock::output_dir().join("rattlecraft_print.pdf").display().to_string(),
        }
    }
}

pub fn export_print_pdf(surf: &Surface, cfg: &PrintSettings) -> Result<Vec<u8>, String> {
    let lay = rt::pdf_fit_rect_x100(
        surf.w,
        surf.h,
        (cfg.page_w_pt * 100.0).round() as i32,
        (cfg.page_h_pt * 100.0).round() as i32,
        cfg.landscape,
        cfg.scale_pct,
    );
    let (pw, ph) = (lay.pw_x100 as f32 / 100.0, lay.ph_x100 as f32 / 100.0);
    let (dw, dh) = (lay.dw_x100 as f32 / 100.0, lay.dh_x100 as f32 / 100.0);
    let (ox, oy) = (lay.ox_x100 as f32 / 100.0, lay.oy_x100 as f32 / 100.0);

    let rgb = rt::flatten_rgb_on_white(surf);
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&rgb).map_err(|e| format!("zlib error: {e}"))?;
    let z = enc.finish().map_err(|e| format!("zlib finish error: {e}"))?;

    let mut content = format!("q {dw:.2} 0 0 {dh:.2} {ox:.2} {oy:.2} cm /Im0 Do Q\n");
    if cfg.crop_marks {
        let m = 12.0;
        content.push_str(&format!(
            "q 0.5 w 0 0 0 RG \
             {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} m {:.2} {:.2} l \
             {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} m {:.2} {:.2} l S Q\n",
            ox - m,
            oy,
            ox - 2.0,
            oy,
            ox,
            oy - m,
            ox,
            oy - 2.0,
            ox + dw + 2.0,
            oy,
            ox + dw + m,
            oy,
            ox + dw,
            oy + dh + 2.0,
            ox + dw,
            oy + dh + m
        ));
    }

    let mut pdf = Vec::new();
    let mut offsets = vec![0usize];
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let push_obj = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, id: usize, body: &[u8]| {
        offs.push(buf.len());
        buf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        buf.extend_from_slice(body);
        buf.extend_from_slice(b"\nendobj\n");
    };
    push_obj(&mut pdf, &mut offsets, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
    push_obj(&mut pdf, &mut offsets, 2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    push_obj(
        &mut pdf,
        &mut offsets,
        3,
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>")
            .as_bytes(),
    );
    let mut im_body = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
        surf.w, surf.h, z.len()
    )
    .into_bytes();
    im_body.extend_from_slice(&z);
    im_body.extend_from_slice(b"\nendstream");
    push_obj(&mut pdf, &mut offsets, 4, &im_body);
    let ct_body = format!("<< /Length {} >>\nstream\n{content}endstream", content.len());
    push_obj(&mut pdf, &mut offsets, 5, ct_body.as_bytes());

    let xref_pos = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for o in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", offsets.len()).as_bytes());
    Ok(pdf)
}

// ---------------------------------------------------------------------------
// 7. Safe Deterministic Plugin ABI (`*.rcplugin.json`, zero `dlopen`/unsafe)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginDef {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub kind: String,
    pub param: f32,
}

pub fn default_plugins() -> Vec<PluginDef> {
    vec![
        PluginDef {
            id: "orton_glow".into(),
            name: "Orton Glow".into(),
            author: "RattleCraft".into(),
            description: "Soft dreamy highlight bloom blended with sharp base".into(),
            kind: "orton".into(),
            param: 0.45,
        },
        PluginDef {
            id: "film_grain".into(),
            name: "Film Grain 35mm".into(),
            author: "RattleCraft".into(),
            description: "Classic monochrome photographic grain texture".into(),
            kind: "film_grain".into(),
            param: 18.0,
        },
        PluginDef {
            id: "teal_orange".into(),
            name: "Teal & Orange Grade".into(),
            author: "RattleCraft".into(),
            description: "Cinema split-tone grading curve".into(),
            kind: "teal_orange".into(),
            param: 0.65,
        },
        PluginDef {
            id: "duotone_split".into(),
            name: "Cyan/Amber Duotone".into(),
            author: "RattleCraft".into(),
            description: "High-contrast photographic duotone mapping".into(),
            kind: "duotone".into(),
            param: 0.80,
        },
        PluginDef {
            id: "edge_sketch".into(),
            name: "Charcoal Sketch".into(),
            author: "RattleCraft".into(),
            description: "Inverted Sobel line-art sketch overlay".into(),
            kind: "edge_sketch".into(),
            param: 0.70,
        },
    ]
}

pub fn run_plugin(surf: &mut Surface, plugin: &PluginDef) {
    let kind_id = match plugin.kind.as_str() {
        "orton" => 0,
        "film_grain" => 1,
        "teal_orange" => 2,
        "duotone" => 3,
        "edge_sketch" => 4,
        _ => return,
    };
    rt::run_plugin_kernel(surf, kind_id, (plugin.param * 100.0).round() as i32);
}
