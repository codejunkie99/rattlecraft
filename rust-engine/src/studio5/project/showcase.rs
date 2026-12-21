//! The example document of the application.

use std::collections::HashMap;

use crate::color_modes::{DataSet, TemplateVar};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::algo::render_clouds;
use crate::rt_core::color::{BlendMode, Rgba8, lerp_u8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{AdjustmentParams, Document, Layer, LayerKind, ShapeKind, ShapeStyle};
use crate::rt_core::paint::{BrushMode, BrushParams, stroke_segment};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec, rasterize_type_layer};

impl StudioSession {
    /// Creates the rich flagship showcase document ("Sierra Dusk.rcraft") demonstrating
    /// gradient fills, procedural clouds, atmospheric mountain silhouettes, glowing sun
    /// with Outer Glow FX, floating vector badge with Drop Shadow, live TrueType Type
    /// layers (Inter SemiBold + JetBrains Mono), and a non-destructive Vibrance adjustment layer.
    pub fn new_showcase_doc() -> Self {
        let w = 960u32;
        let h = 600u32;
        let mut doc = Document::new(w, h, Rgba8::new(11, 18, 36, 255));
        doc.layers[0].name = b"Twilight Sky".to_vec();
        let no_sel = Mask8::new(1, 1, 0);

        // Rich twilight sky gradient
        for y in 0..h {
            let t = ((y as u32) * 255) / h.max(1);
            let r = if t < 150 { lerp_u8(13, 88, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(88, 234, (((t - 150) * 255) / 105).min(255) as u8) };
            let g = if t < 150 { lerp_u8(20, 44, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(44, 118, (((t - 150) * 255) / 105).min(255) as u8) };
            let b = if t < 150 { lerp_u8(52, 110, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(110, 96, (((t - 150) * 255) / 105).min(255) as u8) };
            for x in 0..w {
                doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(r, g, b, 255));
            }
        }

        // Layer 2: Soft Clouds (Screen, 28% opacity)
        let mut clouds = Layer::new_raster(2, b"Atmospheric Clouds", w, h, Rgba8::transparent());
        clouds.pixels = render_clouds(w, h, Rgba8::new(255, 224, 196, 255), Rgba8::new(25, 20, 56, 255), 77);
        clouds.blend = BlendMode::Screen;
        clouds.opacity = 72;
        doc.add_layer(clouds);

        // Layer 3: Glowing Sun (Shape layer with Outer Glow FX)
        let mut sun = Layer::new_raster(3, b"Solstice Sun", 1, 1, Rgba8::transparent());
        sun.kind = LayerKind::Shape;
        sun.has_pixels = false;
        sun.shape = ShapeStyle {
            kind: ShapeKind::Ellipse,
            fill: Rgba8::new(253, 224, 128, 255),
            stroke: Rgba8::white(),
            stroke_width: 0,
            corner_radius: 0,
            sides: 6,
            x: 380,
            y: 120,
            w: 200,
            h: 200,
        };
        sun.effects.outer_glow_on = true;
        sun.effects.outer_glow_color = Rgba8::new(251, 146, 60, 255);
        sun.effects.outer_glow_opacity = 210;
        sun.effects.outer_glow_radius = 18;
        doc.add_layer(sun);

        // Layer 4: Far Mountain Ridge
        let mut ridge1 = Layer::new_raster(4, b"Distant Ridge", w, h, Rgba8::transparent());
        for x in 0..w {
            let xf = x as f32;
            let peak = 335.0
                + (xf * 0.0085).sin() * 48.0
                + (xf * 0.023 + 1.2).cos() * 24.0
                - (xf - 480.0).abs().max(0.0) * -0.02;
            let py = peak.clamp(180.0, h as f32) as u32;
            for y in py..h {
                let d = ((((y - py) as u32) * 255) / (h - py).max(1)).min(255) as u8;
                let col = Rgba8::new(lerp_u8(67, 28, d), lerp_u8(48, 25, d), lerp_u8(94, 58, d), 255);
                ridge1.pixels.set_pixel(x, y, col);
            }
        }
        doc.add_layer(ridge1);

        // Layer 5: Foreground Peak + Lake Reflection
        let mut ridge2 = Layer::new_raster(5, b"Alpine Foreground", w, h, Rgba8::transparent());
        for x in 0..w {
            let xf = x as f32;
            let peak = 420.0
                + (xf * 0.011 + 2.5).sin() * 54.0
                + (xf * 0.031).sin() * 19.0
                - ((xf - 210.0).abs() * 0.01);
            let py = peak.clamp(260.0, h as f32) as u32;
            for y in py..h {
                let d = ((((y - py) as u32) * 255) / (h - py).max(1)).min(255) as u8;
                let col = Rgba8::new(lerp_u8(20, 8, d), lerp_u8(24, 12, d), lerp_u8(48, 26, d), 255);
                ridge2.pixels.set_pixel(x, y, col);
            }
        }
        // Soft warm atmospheric valley mist stroke
        let bp = BrushParams {
            mode: BrushMode::Brush,
            radius: 38,
            hardness: 5,
            opacity: 42,
            flow: 255,
            color: Rgba8::new(253, 186, 116, 110),
            spacing_pct: 35,
        };
        stroke_segment(&mut ridge2.pixels, 240, 360, 720, 360, bp, false, &no_sel);
        doc.add_layer(ridge2);

        // Layer 6: Floating Glass Accent Card (Shape with Drop Shadow & Stroke)
        let mut badge = Layer::new_raster(6, b"Caption Card", 1, 1, Rgba8::transparent());
        badge.kind = LayerKind::Shape;
        badge.has_pixels = false;
        badge.opacity = 225;
        badge.shape = ShapeStyle {
            kind: ShapeKind::RoundedRect,
            fill: Rgba8::new(15, 23, 42, 215),
            stroke: Rgba8::new(148, 163, 184, 125),
            stroke_width: 2,
            corner_radius: 18,
            sides: 4,
            x: 56,
            y: 446,
            w: 510,
            h: 108,
        };
        badge.effects.drop_shadow_on = true;
        badge.effects.drop_shadow_dx = 0;
        badge.effects.drop_shadow_dy = 10;
        badge.effects.drop_shadow_blur = 14;
        badge.effects.drop_shadow_opacity = 165;
        doc.add_layer(badge);

        // Layer 7: Live Type Title Layer
        let mut type_specs = HashMap::new();
        let title_spec = TypeLayerSpec {
            text: "RATTLE CRAFT".into(),
            font: TypeFont::InterSemiBold,
            size_px: 38.0,
            color: Rgba8::new(248, 250, 252, 255),
            x: 84,
            y: 468,
            line_height: 1.15,
            tracking: 1.5,
            align: TextAlign::Left,
        };
        let mut title_layer = Layer::new_raster(7, "Title · Inter SemiBold".as_bytes(), w, h, Rgba8::transparent());
        title_layer.kind = LayerKind::Text;
        rasterize_type_layer(&mut title_layer.pixels, &title_spec);
        title_layer.effects.drop_shadow_on = true;
        title_layer.effects.drop_shadow_dy = 2;
        title_layer.effects.drop_shadow_blur = 4;
        title_layer.effects.drop_shadow_opacity = 120;
        let title_id = title_layer.id;
        doc.add_layer(title_layer);
        type_specs.insert(title_id, title_spec);

        // Layer 8: Subtitle Type Layer
        let sub_spec = TypeLayerSpec {
            text: "Pure Rattle core · 236 AnTT theorems · Native Rune GPU".into(),
            font: TypeFont::JetBrainsMono,
            size_px: 13.5,
            color: Rgba8::new(125, 211, 252, 235),
            x: 86,
            y: 518,
            line_height: 1.25,
            tracking: 0.2,
            align: TextAlign::Left,
        };
        let mut sub_layer = Layer::new_raster(8, "Subtitle · JetBrains Mono".as_bytes(), w, h, Rgba8::transparent());
        sub_layer.kind = LayerKind::Text;
        rasterize_type_layer(&mut sub_layer.pixels, &sub_spec);
        let sub_id = sub_layer.id;
        doc.add_layer(sub_layer);
        type_specs.insert(sub_id, sub_spec);

        // Layer 9: Non-destructive Vibrance Adjustment Layer
        let adj = Layer::new_adjustment(
            9,
            b"Vibrance +22",
            AdjustmentParams::Vibrance { vibrance: 22, saturation: 8 },
        );
        doc.add_layer(adj);

        let mut s = Self::new_blank("Sierra Dusk.rcraft", w, h, Rgba8::transparent());
        s.art_history_snap = composite_document(&doc);
        s.timeline = crate::studio_pro4::TimelineState::from_doc(&doc);
        s.doc = doc;
        s.history_labels = vec!["Open Sierra Dusk.rcraft".into()];
        s.type_specs = type_specs;
        s.paths = vec![VectorPath {
            name: "Sun Arc".into(),
            closed: false,
            nodes: vec![
                BezierNode { x: 240.0, y: 260.0, in_dx: -30.0, in_dy: 20.0, out_dx: 80.0, out_dy: -140.0 },
                BezierNode { x: 480.0, y: 95.0, in_dx: -75.0, in_dy: 0.0, out_dx: 75.0, out_dy: 0.0 },
                BezierNode { x: 720.0, y: 260.0, in_dx: -80.0, in_dy: -140.0, out_dx: 30.0, out_dy: 20.0 },
            ],
        }];
        s.variables = vec![TemplateVar { layer_id: 7, var_name: "headline".into(), is_visibility: false }];
        let data_set = |name: &str, text: &str| DataSet { name: name.into(), values: [("headline".into(), text.into())].into_iter().collect() };
        s.data_sets = vec![
            data_set("Default", "RATTLE CRAFT"),
            data_set("Release v1.0", "RATTLE 1.0"),
            data_set("Night Edition", "MIDNIGHT PRO"),
        ];
        s.curves_pts[0] = vec![(0, 0), (64, 54), (192, 206), (255, 255)];
        s
    }
}
