//! Central reactive studio state for RattleCraft Rune UI.
//! Wraps multi-document `StudioSession` tabs, all 17 interactive tools, GPU `Pixels`
//! viewport buffer, live filter/adjustment previews, Open/Save/Export/Resize modals,
//! layer property editors, FG/BG color picker, History jump, Actions, and toasts.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rattlecraft_engine::algo::{Histogram, compute_histogram};
use rattlecraft_engine::codecs_io::ExportFormat;
use rattlecraft_engine::color::{BlendMode, Rgba8};
use rattlecraft_engine::doc::{AdjustmentParams, Document, FillSpec, LayerKind, ShapeKind};
use rattlecraft_engine::paint::{BrushMode, BrushParams, GradientKind};
use rattlecraft_engine::pro_tools::TransformParams;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::SaveRequest;
use rattlecraft_engine::text_engine::{TextAlign, TypeFont};
use rune::{Pixels, TextEdit};
use serde_json::{Value, json};

use crate::theme::{StudioPalette, StudioTheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Move,
    MarqueeRect,
    MarqueeEllipse,
    Lasso,
    MagneticLasso,
    MagicWand,
    QuickSelect,
    Crop,
    Eyedropper,
    Ruler,
    SpotHealing,
    HealingBrush,
    PatchTool,
    RedEye,
    Brush,
    Pencil,
    MixerBrush,
    ArtHistory,
    ColorReplace,
    CloneStamp,
    Eraser,
    MagicEraser,
    Bucket,
    Gradient,
    BlurTool,
    SharpenTool,
    Smudge,
    Dodge,
    Burn,
    Sponge,
    Pen,
    Shape,
    Type,
    FreeTransform,
    Hand,
    Zoom,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "Move",
            Tool::MarqueeRect => "Rect Marquee",
            Tool::MarqueeEllipse => "Ellipse Marquee",
            Tool::Lasso => "Lasso",
            Tool::MagneticLasso => "Magnetic Lasso",
            Tool::MagicWand => "Magic Wand",
            Tool::QuickSelect => "Quick Select",
            Tool::Crop => "Crop",
            Tool::Eyedropper => "Eyedropper",
            Tool::Ruler => "Ruler",
            Tool::SpotHealing => "Spot Healing",
            Tool::HealingBrush => "Healing Brush",
            Tool::PatchTool => "Patch Tool",
            Tool::RedEye => "Red Eye",
            Tool::MixerBrush => "Mixer Brush",
            Tool::ArtHistory => "Art History",
            Tool::ColorReplace => "Color Replace",
            Tool::FreeTransform => "Free Transform",
            Tool::Brush => "Brush",
            Tool::Pencil => "Pencil",
            Tool::CloneStamp => "Clone Stamp",
            Tool::Eraser => "Eraser",
            Tool::MagicEraser => "Magic Eraser",
            Tool::Bucket => "Paint Bucket",
            Tool::Gradient => "Gradient",
            Tool::BlurTool => "Blur",
            Tool::SharpenTool => "Sharpen",
            Tool::Smudge => "Smudge",
            Tool::Dodge => "Dodge",
            Tool::Burn => "Burn",
            Tool::Sponge => "Sponge",
            Tool::Pen => "Pen",
            Tool::Shape => "Shape",
            Tool::Type => "Type",
            Tool::Hand => "Hand",
            Tool::Zoom => "Zoom",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Move => "V",
            Tool::MarqueeRect | Tool::MarqueeEllipse => "M",
            Tool::Lasso | Tool::MagneticLasso => "L",
            Tool::MagicWand | Tool::QuickSelect => "W",
            Tool::Crop => "C",
            Tool::Eyedropper | Tool::Ruler => "I",
            Tool::SpotHealing | Tool::HealingBrush | Tool::PatchTool | Tool::RedEye => "J",
            Tool::Brush | Tool::MixerBrush | Tool::ColorReplace => "B",
            Tool::ArtHistory => "Y",
            Tool::FreeTransform => "⌘T",
            Tool::Pencil => "N",
            Tool::CloneStamp => "S",
            Tool::Eraser | Tool::MagicEraser => "E",
            Tool::Bucket | Tool::Gradient => "G",
            Tool::BlurTool | Tool::SharpenTool | Tool::Smudge => "R",
            Tool::Dodge | Tool::Burn | Tool::Sponge => "O",
            Tool::Pen => "P",
            Tool::Shape => "U",
            Tool::Type => "T",
            Tool::Hand => "H",
            Tool::Zoom => "Z",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Move => "Drag to reposition active layer",
            Tool::MarqueeRect | Tool::MarqueeEllipse => "Drag to create selection region",
            Tool::Lasso => "Drag freehand outline to create selection",
            Tool::MagneticLasso => "Drag near edges — snaps via Sobel gradients",
            Tool::SpotHealing => "Click or drag blemishes to heal automatically",
            Tool::HealingBrush => "Set Source then drag to blend texture & tone",
            Tool::PatchTool => "Drag active selection to patch from matching region",
            Tool::RedEye => "Click red pupil to neutralize while keeping catchlight",
            Tool::MixerBrush => "Drag wet pigment reservoir blending canvas paint",
            Tool::ArtHistory => "Drag painterly dabs sampling from history snapshot",
            Tool::ColorReplace => "Drag to shift hue/sat while preserving luminance",
            Tool::FreeTransform => "Drag corners to scale, top knob to rotate, body to move",
            Tool::MagicWand => "Click to select matching colors",
            Tool::QuickSelect => "Drag to grow edge-aware selection region",
            Tool::Crop => "Drag crop box · Click Apply Crop",
            Tool::Eyedropper => "Click to sample pixel into active color",
            Tool::Ruler => "Drag to measure distance and angle",
            Tool::Brush => "Drag to paint smooth round brush",
            Tool::Pencil => "Drag to draw crisp hard pixel strokes",
            Tool::CloneStamp => "Click Set Source then drag to clone pixels",
            Tool::Eraser => "Drag to erase alpha on active layer",
            Tool::MagicEraser => "Click to flood-erase matching color to alpha",
            Tool::Bucket => "Click to flood-fill matching region",
            Tool::Gradient => "Drag start→end for gradient fill",
            Tool::BlurTool => "Drag to soften pixels locally",
            Tool::SharpenTool => "Drag to crispen local edge detail",
            Tool::Smudge => "Drag to smear pixels along stroke",
            Tool::Dodge => "Drag to lighten midtones & highlights",
            Tool::Burn => "Drag to darken shadows & midtones",
            Tool::Sponge => "Drag to saturate or desaturate locally",
            Tool::Pen => "Click to add anchor points · Stroke / Fill / Select",
            Tool::Shape => "Drag to place live vector shape",
            Tool::Type => "Click canvas to insert TrueType text",
            Tool::Hand => "Drag to pan canvas in any direction",
            Tool::Zoom => "Click to zoom in · Wheel to zoom",
        }
    }

    pub fn is_brush_like(self) -> bool {
        matches!(
            self,
            Tool::SpotHealing | Tool::HealingBrush | Tool::RedEye | Tool::Brush | Tool::Pencil | Tool::MixerBrush | Tool::ArtHistory | Tool::ColorReplace | Tool::CloneStamp | Tool::Eraser | Tool::BlurTool
                | Tool::SharpenTool | Tool::Smudge | Tool::Dodge | Tool::Burn | Tool::Sponge
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistChannel {
    Colors,
    Luma,
    Red,
    Green,
    Blue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerFilter {
    All,
    Raster,
    Adj,
    Text,
    Shape,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightTab {
    Props,
    Color,
    Histogram,
    Channels,
    Paths,
    Brushes,
    Presets,
    Vars,
    History,
    Actions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveMenu {
    File,
    Edit,
    Image,
    Layer,
    Type,
    Select,
    Filter,
    View,
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    GaussianBlur,
    UnsharpMask,
    HighPass,
    Mosaic,
    AddNoise,
    Twirl,
    Vignette,
    BrightnessContrast,
    Levels,
    Curves,
    Vibrance,
    HueSaturation,
    Posterize,
    Threshold,
}

impl FilterKind {
    pub fn title(self) -> &'static str {
        match self {
            FilterKind::GaussianBlur => "Gaussian Blur",
            FilterKind::UnsharpMask => "Unsharp Mask",
            FilterKind::HighPass => "High Pass",
            FilterKind::Mosaic => "Mosaic Pixelate",
            FilterKind::AddNoise => "Add Noise",
            FilterKind::Twirl => "Twirl Distort",
            FilterKind::Vignette => "Lens Vignette",
            FilterKind::BrightnessContrast => "Brightness / Contrast",
            FilterKind::Levels => "Levels",
            FilterKind::Curves => "Curves",
            FilterKind::Vibrance => "Vibrance",
            FilterKind::HueSaturation => "Hue / Saturation",
            FilterKind::Posterize => "Posterize",
            FilterKind::Threshold => "Threshold",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FilterDialogState {
    pub kind: FilterKind,
    pub param_a: i32,
    pub param_b: i32,
    pub param_c: i32,
    pub backup: Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveModal {
    CommandPalette,
    NewDoc,
    OpenFile,
    ImageSize,
    CanvasSize,
    Filter,
    Curves,
    Print,
    RawOpen,
    ExportAs,
    Proofs,
    BlendPicker,
    LayerStyle,
    Liquify,
    ColorRange,
    ColorPicker,
    Shortcuts,
    ContentAwareFill,
    PerspectiveWarp,
    PuppetWarp,
    CameraRaw,
    GradientMapDialog,
    SelectiveColorDialog,
    SelectAndMask,
    WarpCage,
    BlurGallery,
    BlendIf,
    ColorLab,
    WebSlices,
    Timeline,
    Studio3d,
    AiStudio,
    ShaderLab,
    PrintQueue,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub is_error: bool,
}

pub fn parse_hex_color(s: &str) -> Option<Rgba8> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 && h.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    let a = if h.len() == 8 {
        u8::from_str_radix(&h[6..8], 16).ok()?
    } else {
        255
    };
    Some(Rgba8::new(r, g, b, a))
}

pub struct AppState {
    pub palette: StudioPalette,
    pub dark_mode: bool,
    pub tabs: Vec<StudioSession>,
    pub active_tab: usize,
    pub tool: Tool,
    pub brush_radius: u32,
    pub brush_hardness: u8,
    pub brush_opacity: u8,
    pub wand_tolerance: u8,
    pub wand_contiguous: bool,
    pub gradient_kind: GradientKind,
    pub shape_kind: ShapeKind,
    pub shape_radius: u16,
    pub right_tab: RightTab,
    pub active_menu: Option<ActiveMenu>,
    pub modal: Option<ActiveModal>,
    pub filter_dlg: Option<FilterDialogState>,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub show_rulers: bool,
    pub show_grid: bool,
    pub canvas_pixels: Pixels,
    pub last_render_ms: f32,
    pub histogram: Histogram,
    pub hover_doc: Option<(u32, u32)>,
    pub sampled_rgba: Rgba8,
    pub drag_origin: Option<[f32; 2]>,
    pub drag_last_doc: Option<(i32, i32)>,
    pub drag_current: Option<[f32; 2]>,
    pub crop_rect: Option<[u32; 4]>,
    pub palette_edit: TextEdit,
    pub new_doc_w: u32,
    pub new_doc_h: u32,
    pub new_doc_bg: u8,
    pub open_path_edit: TextEdit,
    pub recent_files: Vec<String>,
    pub resize_w: u32,
    pub resize_h: u32,
    pub resize_lock_aspect: bool,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub canvas_anchor: (u8, u8),
    pub export_fmt: ExportFormat,
    pub export_quality: u8,
    pub export_scale: u32,
    pub export_est_bytes: usize,
    pub export_path_edit: TextEdit,
    pub type_text_edit: TextEdit,
    pub rename_edit: TextEdit,
    pub hex_edit: TextEdit,
    pub edit_bg_color: bool,
    pub quick_mask: bool,
    pub sponge_sat: bool,
    pub clone_src: Option<(i32, i32)>,
    pub clone_pick_mode: bool,
    pub clone_offset: Option<(i32, i32)>,
    pub clone_snap: Option<rattlecraft_engine::raster::Surface>,
    pub lasso_pts: Vec<(f32, f32)>,
    pub pen_pts: Vec<(f32, f32)>,
    pub ruler_line: Option<([f32; 2], [f32; 2])>,
    pub hist_channel: HistChannel,
    pub layer_filter: LayerFilter,
    pub curves_ch: usize,
    pub curves_backup: Option<Document>,
    pub curves_drag_idx: Option<usize>,
    pub tf_active: TransformParams,
    pub tf_drag_mode: Option<u8>,
    pub tf_backup: Option<Document>,
    pub bezier_drag: Option<(usize, u8)>,
    pub inline_type_active: bool,
    pub inline_type_id: Option<u32>,
    pub layer_drag_from: Option<usize>,
    pub layer_drag_over: Option<usize>,
    pub raw_path_edit: TextEdit,
    pub raw_ev_tenths: i32,
    pub raw_warmth_tenths: i32,
    pub print_path_edit: TextEdit,
    pub var_name_edit: TextEdit,
    pub dataset_name_edit: TextEdit,
    pub patch_drag_start: Option<(i32, i32)>,
    pub heal_pick_mode: bool,
    pub heal_offset: Option<(i32, i32)>,
    pub stroke_seed: u64,
    // Flagship Studio features: Guides, Snap, Compare, Navigator, Layer Style, Liquify, Color Range, Color Picker
    pub show_guides: bool,
    pub snap_enabled: bool,
    pub show_compare: bool,
    pub compare_split: f32,
    pub show_navigator: bool,
    pub before_rgba: Vec<u8>,
    pub nav_pixels: Pixels,
    pub layer_style_backup: Option<Document>,
    pub liquify_mode: rattlecraft_engine::studio_fx::LiquifyMode,
    pub liquify_radius: u32,
    pub liquify_strength: u8,
    pub liquify_surf: Option<rattlecraft_engine::raster::Surface>,
    pub liquify_orig: Option<rattlecraft_engine::raster::Surface>,
    pub liquify_pixels: Pixels,
    pub liquify_drag_last: Option<(f32, f32)>,
    pub cr_target: Rgba8,
    pub cr_fuzziness: u8,
    pub cr_invert: bool,
    pub cr_preview_pixels: Pixels,
    pub cp_hue: f32,
    pub cp_sat: f32,
    pub cp_val: f32,
    pub cp_sv_pixels: Pixels,
    pub cp_hue_pixels: Pixels,
    pub cp_for_bg: bool,
    // Studio v2 modals: Content-Aware Fill, Perspective Warp, Puppet Warp, Camera Raw, Gradient Map, Selective Color, Actions
    pub caf_params: rattlecraft_engine::studio_pro2::ContentAwareParams,
    pub caf_orig: Option<rattlecraft_engine::raster::Surface>,
    pub caf_preview_pixels: Pixels,
    pub pw_quad: rattlecraft_engine::studio_pro2::PerspectiveQuad,
    pub pw_orig: Option<rattlecraft_engine::raster::Surface>,
    pub pw_drag_corner: Option<usize>,
    pub pw_preview_pixels: Pixels,
    pub pup_pins: Vec<rattlecraft_engine::studio_pro2::PuppetPin>,
    pub pup_rigidity: rattlecraft_engine::studio_pro2::PuppetRigidity,
    pub pup_show_mesh: bool,
    pub pup_drag_idx: Option<usize>,
    pub pup_orig: Option<rattlecraft_engine::raster::Surface>,
    pub pup_preview_pixels: Pixels,
    pub acr_params: rattlecraft_engine::studio_pro2::CameraRawParams,
    pub acr_orig: Option<rattlecraft_engine::raster::Surface>,
    pub acr_compare: bool,
    pub acr_preview_pixels: Pixels,
    pub acr_hist: Histogram,
    pub gm_stops: Vec<rattlecraft_engine::studio_pro2::GradientMapStop>,
    pub gm_selected: usize,
    pub gm_orig: Option<rattlecraft_engine::raster::Surface>,
    pub gm_bar_pixels: Pixels,
    pub gm_preview_pixels: Pixels,
    pub sc_state: rattlecraft_engine::studio_pro2::SelectiveColorState,
    pub sc_range_idx: usize,
    pub sc_orig: Option<rattlecraft_engine::raster::Surface>,
    pub sc_preview_pixels: Pixels,
    pub action_name_edit: TextEdit,
    pub action_json_path_edit: TextEdit,
    // Studio v3 (Phases 1–4)
    pub sm_params: rattlecraft_engine::studio_pro3::SelectMaskParams,
    pub sm_preview_pixels: Pixels,
    pub wc_cage: rattlecraft_engine::studio_pro3::WarpCage,
    pub wc_drag: Option<(usize, usize)>,
    pub wc_preview_pixels: Pixels,
    pub bg_mode: rattlecraft_engine::studio_pro3::BlurGalleryMode,
    pub bg_amount: i32,
    pub bg_focus_pct: u8,
    pub bg_preview_pixels: Pixels,
    pub cl_hue_shift: i32,
    pub cl_preview_pixels: Pixels,
    pub slices_dir_edit: TextEdit,
    pub workspace_preset: u8,
    // Studio v4 (Timeline/GIF, 3D, Local AI, Shader VM, Print Queue, Autosave)
    pub tl_preview_pixels: Pixels,
    pub gif_path_edit: TextEdit,
    pub s3d_preview_pixels: Pixels,
    pub ai_preview_mode: String,
    pub ai_expand_pct: u8,
    pub ai_denoise_str: u8,
    pub ai_preview_pixels: Pixels,
    pub shader_edit: TextEdit,
    pub shader_err: Option<String>,
    pub sh_preview_pixels: Pixels,
    pub last_autosave: Instant,
    pub autosave_interval_s: u64,
    pub toasts: Vec<Toast>,
    #[allow(dead_code)]
    pub headless: bool,
}

/// The example documents of the repository. The folder `examples` is next to the program or the
/// current directory, or next to one of their parent directories. The list has no missing files.
fn example_files() -> Vec<String> {
    let program = std::env::current_exe().ok();
    let current = std::env::current_dir().ok();
    let folder = [program.as_deref(), current.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(Path::ancestors)
        .map(|dir| dir.join("examples"))
        .find(|dir| dir.join("sierra_dusk.rcraft").is_file());
    let files = folder.map(|dir| ["rcraft", "psd", "png"].map(|ext| dir.join(format!("sierra_dusk.{ext}"))));
    files.into_iter().flatten().filter(|f| f.is_file()).map(|f| f.display().to_string()).collect()
}

impl AppState {
    pub fn new(headless: bool) -> Self {
        let doc = StudioSession::new_showcase_doc();
        let examples = example_files();
        let mut s = Self {
            palette: StudioPalette::ProMedium,
            dark_mode: true,
            tabs: vec![doc],
            active_tab: 0,
            tool: Tool::Brush,
            brush_radius: 14,
            brush_hardness: 75,
            brush_opacity: 235,
            wand_tolerance: 28,
            wand_contiguous: true,
            gradient_kind: GradientKind::Linear,
            shape_kind: ShapeKind::RoundedRect,
            shape_radius: 14,
            right_tab: RightTab::Props,
            active_menu: None,
            modal: None,
            filter_dlg: None,
            zoom: 1.0,
            pan: [0.0, 0.0],
            show_rulers: true,
            show_grid: false,
            canvas_pixels: Pixels::new(),
            last_render_ms: 0.0,
            histogram: compute_histogram(&rattlecraft_engine::raster::Surface::blank(1, 1)),
            hover_doc: None,
            sampled_rgba: Rgba8::new(56, 189, 248, 255),
            drag_origin: None,
            drag_last_doc: None,
            drag_current: None,
            crop_rect: None,
            palette_edit: TextEdit::new(""),
            new_doc_w: 1280,
            new_doc_h: 720,
            new_doc_bg: 0,
            open_path_edit: TextEdit::new(examples.iter().find(|p| p.ends_with(".psd")).cloned().unwrap_or_default()),
            recent_files: examples,
            resize_w: 960,
            resize_h: 600,
            resize_lock_aspect: true,
            canvas_w: 1200,
            canvas_h: 800,
            canvas_anchor: (1, 1),
            export_fmt: ExportFormat::Psd,
            export_quality: 92,
            export_scale: 100,
            export_est_bytes: 0,
            export_path_edit: TextEdit::new("/tmp/rattlecraft_export.psd"),
            type_text_edit: TextEdit::new("RattleCraft"),
            rename_edit: TextEdit::new("Vibrance +22"),
            hex_edit: TextEdit::new("#38BDF8"),
            edit_bg_color: false,
            quick_mask: false,
            sponge_sat: true,
            clone_src: None,
            clone_pick_mode: true,
            clone_offset: None,
            clone_snap: None,
            lasso_pts: Vec::new(),
            pen_pts: Vec::new(),
            ruler_line: None,
            hist_channel: HistChannel::Colors,
            layer_filter: LayerFilter::All,
            curves_ch: 0,
            curves_backup: None,
            curves_drag_idx: None,
            tf_active: TransformParams::default(),
            tf_drag_mode: None,
            tf_backup: None,
            bezier_drag: None,
            inline_type_active: false,
            inline_type_id: None,
            layer_drag_from: None,
            layer_drag_over: None,
            raw_path_edit: TextEdit::new("/tmp/sample.raw"),
            raw_ev_tenths: 0,
            raw_warmth_tenths: 0,
            print_path_edit: TextEdit::new("/tmp/rattlecraft_print.pdf"),
            var_name_edit: TextEdit::new("headline"),
            dataset_name_edit: TextEdit::new("Edition B"),
            patch_drag_start: None,
            heal_pick_mode: true,
            heal_offset: None,
            stroke_seed: 1,
            show_guides: true,
            snap_enabled: true,
            show_compare: false,
            compare_split: 0.5,
            show_navigator: false,
            before_rgba: Vec::new(),
            nav_pixels: Pixels::new(),
            layer_style_backup: None,
            liquify_mode: rattlecraft_engine::studio_fx::LiquifyMode::ForwardWarp,
            liquify_radius: 48,
            liquify_strength: 65,
            liquify_surf: None,
            liquify_orig: None,
            liquify_pixels: Pixels::new(),
            liquify_drag_last: None,
            cr_target: Rgba8::new(251, 146, 60, 255),
            cr_fuzziness: 65,
            cr_invert: false,
            cr_preview_pixels: Pixels::new(),
            cp_hue: 199.0,
            cp_sat: 0.77,
            cp_val: 0.97,
            cp_sv_pixels: Pixels::new(),
            cp_hue_pixels: Pixels::new(),
            cp_for_bg: false,
            caf_params: rattlecraft_engine::studio_pro2::ContentAwareParams::default(),
            caf_orig: None,
            caf_preview_pixels: Pixels::new(),
            pw_quad: rattlecraft_engine::studio_pro2::PerspectiveQuad::default(),
            pw_orig: None,
            pw_drag_corner: None,
            pw_preview_pixels: Pixels::new(),
            pup_pins: Vec::new(),
            pup_rigidity: rattlecraft_engine::studio_pro2::PuppetRigidity::Normal,
            pup_show_mesh: true,
            pup_drag_idx: None,
            pup_orig: None,
            pup_preview_pixels: Pixels::new(),
            acr_params: rattlecraft_engine::studio_pro2::CameraRawParams::default(),
            acr_orig: None,
            acr_compare: false,
            acr_preview_pixels: Pixels::new(),
            acr_hist: compute_histogram(&rattlecraft_engine::raster::Surface::blank(1, 1)),
            gm_stops: rattlecraft_engine::studio_pro2::gradient_map_palettes()[0].stops.clone(),
            gm_selected: 0,
            gm_orig: None,
            gm_bar_pixels: Pixels::new(),
            gm_preview_pixels: Pixels::new(),
            sc_state: rattlecraft_engine::studio_pro2::SelectiveColorState::default(),
            sc_range_idx: 0,
            sc_orig: None,
            sc_preview_pixels: Pixels::new(),
            action_name_edit: TextEdit::new("My Action"),
            action_json_path_edit: TextEdit::new("/tmp/rattlecraft_actions.json"),
            sm_params: rattlecraft_engine::studio_pro3::SelectMaskParams::default(),
            sm_preview_pixels: Pixels::new(),
            wc_cage: rattlecraft_engine::studio_pro3::WarpCage::default(),
            wc_drag: None,
            wc_preview_pixels: Pixels::new(),
            bg_mode: rattlecraft_engine::studio_pro3::BlurGalleryMode::Iris,
            bg_amount: 10,
            bg_focus_pct: 55,
            bg_preview_pixels: Pixels::new(),
            cl_hue_shift: 0,
            cl_preview_pixels: Pixels::new(),
            slices_dir_edit: TextEdit::new("/tmp/rattlecraft_slices"),
            workspace_preset: 0,
            tl_preview_pixels: Pixels::new(),
            gif_path_edit: TextEdit::new("/tmp/rattlecraft_anim.gif"),
            s3d_preview_pixels: Pixels::new(),
            ai_preview_mode: "expand".into(),
            ai_expand_pct: 20,
            ai_denoise_str: 36,
            ai_preview_pixels: Pixels::new(),
            shader_edit: TextEdit::new(rattlecraft_engine::studio_pro4::shader_plugin_presets()[0].code),
            shader_err: None,
            sh_preview_pixels: Pixels::new(),
            last_autosave: Instant::now(),
            autosave_interval_s: 45,
            toasts: Vec::new(),
            headless,
        };
        s.recomposite();
        s
    }

    pub fn theme(&self) -> &'static StudioTheme {
        if !self.dark_mode && self.palette.is_dark() {
            StudioPalette::ProLight.tokens()
        } else {
            self.palette.tokens()
        }
    }

    pub fn cycle_palette(&mut self) {
        self.palette = self.palette.next();
        self.dark_mode = self.palette.is_dark();
    }

    pub fn session(&self) -> &StudioSession {
        &self.tabs[self.active_tab.min(self.tabs.len() - 1)]
    }

    pub fn session_mut(&mut self) -> &mut StudioSession {
        let i = self.active_tab.min(self.tabs.len() - 1);
        &mut self.tabs[i]
    }

    pub fn active_color(&self) -> Rgba8 {
        if self.edit_bg_color {
            self.session().background
        } else {
            self.session().foreground
        }
    }

    pub fn set_active_color(&mut self, c: Rgba8) {
        self.hex_edit = TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
        if self.edit_bg_color {
            self.session_mut().background = c;
        } else {
            self.session_mut().foreground = c;
        }
    }

    pub fn select_layer(&mut self, idx: usize) {
        let len = self.session().doc.layers.len();
        if idx >= len {
            return;
        }
        self.session_mut().doc.active_layer = idx;
        let name = self.session().layer_name(idx);
        self.rename_edit = TextEdit::new(name);
        let lid = self.session().doc.layers[idx].id;
        if let Some(spec) = self.session().type_specs.get(&lid).cloned() {
            self.type_text_edit = TextEdit::new(spec.text);
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toasts.push(Toast { text: msg.into(), is_error });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    pub fn recomposite(&mut self) {
        let t0 = Instant::now();
        let flat = self.session().composite_rgba();
        self.histogram = compute_histogram(&flat);
        let mut rgba = self.session().composite_checker_parallel(&flat, 10);
        if self.quick_mask && self.session().doc.has_selection {
            let sel = &self.session().doc.selection;
            let w = flat.w as usize;
            let h = flat.h as usize;
            for y in 0..h {
                for x in 0..w {
                    let m = sel.get((x as u32).min(sel.w.saturating_sub(1)), (y as u32).min(sel.h.saturating_sub(1)));
                    if m < 255 {
                        let o = (y * w + x) * 4;
                        let tint = ((255 - m) as u32 * 128 / 255) as u8;
                        rgba[o] = rattlecraft_engine::color::lerp_u8(rgba[o], 235, tint);
                        rgba[o + 1] = rattlecraft_engine::color::lerp_u8(rgba[o + 1], 45, tint);
                        rgba[o + 2] = rattlecraft_engine::color::lerp_u8(rgba[o + 2], 65, tint);
                    }
                }
            }
        }
        if self.before_rgba.len() != rgba.len() {
            self.before_rgba = rgba.clone();
        }
        let nav_src = rgba.clone();
        if self.show_compare && self.before_rgba.len() == rgba.len() {
            let split_x = (flat.w as f32 * self.compare_split.clamp(0.05, 0.95)).round() as u32;
            rgba = rattlecraft_engine::studio_fx::apply_before_after_split(&rgba, &self.before_rgba, flat.w, flat.h, split_x);
        }
        self.canvas_pixels = Pixels::from_rgba(flat.w, flat.h, rgba);
        // Compact 172px-wide thumbnail for Navigator minimap
        let tw = 172u32;
        let th = ((flat.h as u64 * tw as u64) / flat.w.max(1) as u64).clamp(16, 160) as u32;
        let mut thumb = Vec::with_capacity((tw * th * 4) as usize);
        for y in 0..th {
            let sy = ((y as u64 * flat.h as u64) / th as u64).min(flat.h.saturating_sub(1) as u64) as usize;
            for x in 0..tw {
                let sx = ((x as u64 * flat.w as u64) / tw as u64).min(flat.w.saturating_sub(1) as u64) as usize;
                let o = (sy * flat.w as usize + sx) * 4;
                thumb.extend_from_slice(&nav_src[o..o + 4]);
            }
        }
        self.nav_pixels = Pixels::from_rgba(tw, th, thumb);
        self.last_render_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    pub fn dispatch(&mut self, id: &str, params: Value) {
        self.active_menu = None;
        match id {
            "edit.search" => {
                self.palette_edit = TextEdit::new("");
                self.modal = Some(ActiveModal::CommandPalette);
                return;
            }
            "file.new" => {
                self.modal = Some(ActiveModal::NewDoc);
                return;
            }
            "file.open" => {
                self.modal = Some(ActiveModal::OpenFile);
                return;
            }
            "file.close" => {
                self.close_tab(self.active_tab);
                return;
            }
            "file.save" => {
                if let Some(existing) = self.session().path.clone() {
                    let p = existing.display().to_string();
                    match self.session_mut().dispatch("file.save", &json!({"path": p})) {
                        Ok(v) => self.toast(format!("Saved {} bytes → {p}", v["bytes"]), false),
                        Err(e) => self.toast(e, true),
                    }
                    return;
                }
                self.update_export_estimate();
                self.modal = Some(ActiveModal::ExportAs);
                return;
            }
            "file.export.exportAs" => {
                self.update_export_estimate();
                self.modal = Some(ActiveModal::ExportAs);
                return;
            }
            "file.export.quickExportAsPng" => {
                let p = format!("/tmp/{}.png", self.session().title.replace([' ', '.'], "_"));
                match self.session_mut().dispatch(id, &json!({"path": p})) {
                    Ok(v) => {
                        self.remember_recent(&p);
                        self.toast(format!("Exported {} bytes → {p}", v["bytes"]), false);
                    }
                    Err(e) => self.toast(e, true),
                }
                return;
            }
            "image.imageSize" => {
                self.resize_w = self.session().doc.w;
                self.resize_h = self.session().doc.h;
                self.modal = Some(ActiveModal::ImageSize);
                return;
            }
            "image.canvasSize" => {
                self.canvas_w = self.session().doc.w;
                self.canvas_h = self.session().doc.h;
                self.canvas_anchor = (1, 1);
                self.modal = Some(ActiveModal::CanvasSize);
                return;
            }
            "view.zoomIn" => {
                self.zoom = (self.zoom * 1.25).clamp(0.1, 16.0);
                return;
            }
            "view.zoomOut" => {
                self.zoom = (self.zoom / 1.25).clamp(0.1, 16.0);
                return;
            }
            "view.fitOnScreen" => {
                self.zoom = 0.92;
                self.pan = [0.0, 0.0];
                return;
            }
            "view.actualPixels" => {
                self.zoom = 1.0;
                self.pan = [0.0, 0.0];
                return;
            }
            "view.toggleRulers" => {
                self.show_rulers = !self.show_rulers;
                return;
            }
            "view.toggleGrid" => {
                self.show_grid = !self.show_grid;
                return;
            }
            "view.toggleTheme" => {
                self.cycle_palette();
                return;
            }
            "view.toggleQuickMask" => {
                self.quick_mask = !self.quick_mask;
                self.recomposite();
                self.toast(if self.quick_mask { "Quick Mask ON" } else { "Quick Mask OFF" }, false);
                return;
            }
            "help.proofs" => {
                self.modal = Some(ActiveModal::Proofs);
                return;
            }
            "image.adjustments.curvesSpline" => {
                self.curves_backup = Some(self.session().doc.clone_doc());
                self.modal = Some(ActiveModal::Curves);
                self.preview_curves_spline();
                return;
            }
            "edit.freeTransform" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.tf_backup = Some(self.session().doc.clone_doc());
                self.tf_active = TransformParams::default();
                self.tool = Tool::FreeTransform;
                self.toast("Free Transform active — drag handles or Apply", false);
                return;
            }
            "file.print" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.modal = Some(ActiveModal::Print);
                return;
            }
            "file.openRaw" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.modal = Some(ActiveModal::RawOpen);
                return;
            }
            "filter.liquify" => {
                self.open_liquify();
                return;
            }
            "select.colorRange" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.open_color_range();
                return;
            }
            "layer.layerStyle.dialog" => {
                self.open_layer_style();
                return;
            }
            "edit.colorPicker" => {
                self.open_color_picker(self.edit_bg_color);
                return;
            }
            "view.toggleGuides" => {
                self.show_guides = !self.show_guides;
                self.toast(if self.show_guides { "Guides ON" } else { "Guides OFF" }, false);
                return;
            }
            "view.toggleSnap" => {
                self.snap_enabled = !self.snap_enabled;
                self.toast(if self.snap_enabled { "Snap to Guides ON" } else { "Snap to Guides OFF" }, false);
                return;
            }
            "view.toggleCompare" => {
                self.show_compare = !self.show_compare;
                self.recomposite();
                self.toast(if self.show_compare { "Before/After Compare ON" } else { "Before/After Compare OFF" }, false);
                return;
            }
            "view.toggleNavigator" => {
                self.show_navigator = !self.show_navigator;
                return;
            }
            "help.shortcuts" => {
                self.modal = Some(ActiveModal::Shortcuts);
                return;
            }
            "edit.contentAwareFill" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.open_content_aware_fill();
                return;
            }
            "edit.perspectiveWarp" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.open_perspective_warp();
                return;
            }
            "edit.puppetWarp" => {
                self.open_puppet_warp();
                return;
            }
            "filter.cameraRaw" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.open_camera_raw();
                return;
            }
            "image.adjustments.gradientMapDialog" => {
                self.open_gradient_map_dialog();
                return;
            }
            "image.adjustments.selectiveColorDialog" => {
                self.open_selective_color_dialog();
                return;
            }
            "select.selectAndMask" => {
                self.open_select_mask();
                return;
            }
            "edit.warpCage" => {
                self.open_warp_cage();
                return;
            }
            "filter.blurGallery" => {
                self.open_blur_gallery();
                return;
            }
            "layer.layerStyle.extended" => {
                self.modal = Some(ActiveModal::BlendIf);
                return;
            }
            "image.colorLab" => {
                self.open_color_lab();
                return;
            }
            "file.export.webSlices" if params.is_null() || params.as_object().map_or(true, |m| m.is_empty()) => {
                self.modal = Some(ActiveModal::WebSlices);
                return;
            }
            "window.timeline" => {
                self.open_timeline();
                return;
            }
            "window.studio3d" => {
                self.open_studio_3d();
                return;
            }
            "image.ai.studio" => {
                self.open_ai_studio();
                return;
            }
            "filter.shaderPluginLab" => {
                self.open_shader_lab();
                return;
            }
            "file.printQueue" => {
                self.modal = Some(ActiveModal::PrintQueue);
                return;
            }
            "select.quickSelect" => {
                self.tool = Tool::QuickSelect;
                self.toast("Quick Select active — drag to grow edge-aware selection", false);
                return;
            }
            "filter.blur.gaussianBlur" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::GaussianBlur, 6, 0, 0);
                return;
            }
            "filter.sharpen.unsharpMask" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::UnsharpMask, 2, 110, 0);
                return;
            }
            "filter.other.highPass" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::HighPass, 4, 0, 0);
                return;
            }
            "filter.pixelate.mosaic" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Mosaic, 12, 0, 0);
                return;
            }
            "filter.noise.addNoise" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::AddNoise, 24, 1, 0);
                return;
            }
            "filter.distort.twirl" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Twirl, 140, 0, 0);
                return;
            }
            "filter.lens.vignette" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Vignette, 55, 0, 0);
                return;
            }
            "image.adjustments.brightnessContrast" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::BrightnessContrast, 16, 20, 0);
                return;
            }
            "image.adjustments.levels" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Levels, 10, 245, 110);
                return;
            }
            "image.adjustments.curves" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Curves, -12, 18, 12);
                return;
            }
            "image.adjustments.vibrance" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Vibrance, 35, 10, 0);
                return;
            }
            "image.adjustments.hueSaturation" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::HueSaturation, 20, 15, 0);
                return;
            }
            "image.adjustments.posterize" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Posterize, 5, 0, 0);
                return;
            }
            "image.adjustments.threshold" if params.get("direct").is_none() => {
                self.open_filter_dialog(FilterKind::Threshold, 128, 0, 0);
                return;
            }
            _ => {}
        }
        match self.session_mut().dispatch(id, &params) {
            Ok(_) => {
                let idx = self.session().active_layer_idx();
                let nm = self.session().layer_name(idx);
                self.rename_edit = TextEdit::new(nm);
                self.recomposite();
                self.toast(format!("Ran {id}"), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub fn remember_recent(&mut self, path: &str) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_string());
        self.recent_files.truncate(6);
    }

    pub fn open_file_from_path(&mut self, path_str: &str) {
        let path = PathBuf::from(path_str.trim());
        let mut sess = StudioSession::new_blank("Opened", 1, 1, Rgba8::transparent());
        sess.io = self.session().io.clone();
        match sess.open_path(&path) {
            Ok(()) => {
                let title = sess.title.clone();
                self.tabs.push(sess);
                self.active_tab = self.tabs.len() - 1;
                self.remember_recent(path_str.trim());
                self.modal = None;
                let nm = self.session().layer_name(self.session().active_layer_idx());
                self.rename_edit = TextEdit::new(nm);
                self.recomposite();
                self.toast(format!("Opened {title}"), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub fn apply_image_size(&mut self) {
        let w = self.resize_w.clamp(16, 8192);
        let h = self.resize_h.clamp(16, 8192);
        let _ = self.session_mut().dispatch("image.imageSize", &json!({"width": w, "height": h}));
        self.modal = None;
        self.recomposite();
        self.toast(format!("Resized image to {w}×{h}"), false);
    }

    pub fn apply_canvas_size(&mut self) {
        let w = self.canvas_w.clamp(16, 8192);
        let h = self.canvas_h.clamp(16, 8192);
        let (ax, ay) = self.canvas_anchor;
        let _ = self.session_mut().dispatch("image.canvasSize", &json!({"width": w, "height": h, "ax": ax, "ay": ay}));
        self.modal = None;
        self.recomposite();
        self.toast(format!("Resized canvas to {w}×{h}"), false);
    }

    pub fn open_filter_dialog(&mut self, kind: FilterKind, a: i32, b: i32, c: i32) {
        let backup = self.session().doc.clone_doc();
        self.filter_dlg = Some(FilterDialogState { kind, param_a: a, param_b: b, param_c: c, backup });
        self.modal = Some(ActiveModal::Filter);
        self.apply_filter_preview();
    }

    pub fn apply_filter_preview(&mut self) {
        let Some(fd) = self.filter_dlg.clone() else { return; };
        self.session_mut().doc = fd.backup.clone_doc();
        let (cmd, params) = match fd.kind {
            FilterKind::GaussianBlur => ("filter.blur.gaussianBlur", json!({"radius": fd.param_a.max(0), "direct": true})),
            FilterKind::UnsharpMask => ("filter.sharpen.unsharpMask", json!({"radius": fd.param_a.max(1), "amount": fd.param_b.max(0), "direct": true})),
            FilterKind::HighPass => ("filter.other.highPass", json!({"radius": fd.param_a.max(1), "direct": true})),
            FilterKind::Mosaic => ("filter.pixelate.mosaic", json!({"cell": fd.param_a.max(2), "direct": true})),
            FilterKind::AddNoise => ("filter.noise.addNoise", json!({"amount": fd.param_a.clamp(0, 100), "mono": fd.param_b != 0, "direct": true})),
            FilterKind::Twirl => ("filter.distort.twirl", json!({"angle": fd.param_a, "direct": true})),
            FilterKind::Vignette => ("filter.lens.vignette", json!({"strength": fd.param_a.clamp(0, 100), "direct": true})),
            FilterKind::BrightnessContrast => ("image.adjustments.brightnessContrast", json!({"brightness": fd.param_a, "contrast": fd.param_b, "direct": true})),
            FilterKind::Levels => ("image.adjustments.levels", json!({"in_black": fd.param_a.clamp(0, 250), "in_white": fd.param_b.clamp(5, 255), "gamma_x100": fd.param_c.clamp(20, 400), "direct": true})),
            FilterKind::Curves => ("image.adjustments.curves", json!({"shadows": fd.param_a, "midtones": fd.param_b, "highlights": fd.param_c, "direct": true})),
            FilterKind::Vibrance => ("image.adjustments.vibrance", json!({"vibrance": fd.param_a, "saturation": fd.param_b, "direct": true})),
            FilterKind::HueSaturation => ("image.adjustments.hueSaturation", json!({"hue": fd.param_a, "saturation": fd.param_b, "lightness": fd.param_c, "direct": true})),
            FilterKind::Posterize => ("image.adjustments.posterize", json!({"levels": fd.param_a.clamp(2, 32), "direct": true})),
            FilterKind::Threshold => ("image.adjustments.threshold", json!({"level": fd.param_a.clamp(0, 255), "direct": true})),
        };
        let prev_past = std::mem::take(&mut self.session_mut().past);
        let prev_lbls = std::mem::take(&mut self.session_mut().history_labels);
        let prev_fut = std::mem::take(&mut self.session_mut().future);
        let _ = self.session_mut().dispatch(cmd, &params);
        self.session_mut().past = prev_past;
        self.session_mut().history_labels = prev_lbls;
        self.session_mut().future = prev_fut;
        self.recomposite();
    }

    pub fn commit_filter_dialog(&mut self) {
        if let Some(fd) = self.filter_dlg.take() {
            let label = fd.kind.title().to_string();
            let modified = self.session().doc.clone_doc();
            self.session_mut().doc = fd.backup;
            self.session_mut().push_history(label);
            self.session_mut().doc = modified;
            self.recomposite();
            self.toast("Applied filter", false);
        }
        self.modal = None;
    }

    pub fn cancel_filter_dialog(&mut self) {
        if let Some(fd) = self.filter_dlg.take() {
            self.session_mut().doc = fd.backup;
            self.recomposite();
        }
        self.modal = None;
    }

    pub fn create_new_tab(&mut self) {
        let bg = match self.new_doc_bg {
            1 => Rgba8::white(),
            2 => Rgba8::black(),
            _ => Rgba8::transparent(),
        };
        let n = self.tabs.len() + 1;
        let sess = StudioSession::new_blank(format!("Untitled-{n}.rcraft"), self.new_doc_w.clamp(16, 8192), self.new_doc_h.clamp(16, 8192), bg);
        self.tabs.push(sess);
        self.active_tab = self.tabs.len() - 1;
        self.modal = None;
        self.rename_edit = TextEdit::new("Background");
        self.recomposite();
        self.toast("Created new document", false);
    }

    pub fn close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        self.recomposite();
    }

    /// Encodes the document for the export. The extension of the path selects the format, so a
    /// format without a button also works. A path without an extension uses the selected button.
    fn encode_export(&self) -> Result<Vec<u8>, String> {
        let path = Path::new(&self.export_path_edit.text);
        let ext = path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase);
        self.session().encode_document(&SaveRequest {
            ext: ext.as_deref().unwrap_or(self.export_fmt.ext()),
            quality: self.export_quality,
            scale_pct: self.export_scale,
            params: &Value::Null,
        })
    }

    pub fn update_export_estimate(&mut self) {
        if let Ok(bytes) = self.encode_export() {
            self.export_est_bytes = bytes.len();
        }
    }

    pub fn execute_export(&mut self) {
        let path_str = self.export_path_edit.text.clone();
        match self.encode_export() {
            Ok(bytes) => {
                if let Err(e) = self.session().io.write(&path_str, &bytes) {
                    self.toast(format!("Write failed: {e}"), true);
                } else {
                    self.export_est_bytes = bytes.len();
                    self.remember_recent(&path_str);
                    self.toast(format!("Exported {:.1} KB → {}", bytes.len() as f32 / 1024.0, path_str), false);
                    self.modal = None;
                }
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub fn mutate_active_adjustment(&mut self, f: impl FnOnce(&mut AdjustmentParams)) {
        let idx = self.session().active_layer_idx();
        if let Some(l) = self.session_mut().doc.layers.get_mut(idx) {
            if l.kind == LayerKind::Adjustment {
                f(&mut l.adjustment);
                self.session_mut().dirty = true;
            }
        }
        self.recomposite();
    }

    pub fn mutate_active_fill(&mut self, f: impl FnOnce(&mut FillSpec)) {
        let idx = self.session().active_layer_idx();
        if let Some(l) = self.session_mut().doc.layers.get_mut(idx) {
            if l.kind == LayerKind::Fill {
                f(&mut l.fill);
                self.session_mut().dirty = true;
            }
        }
        self.recomposite();
    }

    pub fn mutate_active_type(&mut self, f: impl FnOnce(&mut rattlecraft_engine::text_engine::TypeLayerSpec)) {
        let idx = self.session().active_layer_idx();
        let Some(lid) = self.session().doc.layers.get(idx).map(|l| l.id) else { return; };
        if let Some(spec) = self.session_mut().type_specs.get_mut(&lid) {
            f(spec);
            self.session_mut().rerasterize_type_layer(lid);
            self.recomposite();
        }
    }

    pub fn apply_type_text_edit(&mut self) {
        let txt = self.type_text_edit.text.clone();
        self.mutate_active_type(|sp| sp.text = txt);
    }

    pub fn set_type_font(&mut self, font: TypeFont) {
        self.mutate_active_type(|sp| sp.font = font);
    }

    pub fn set_type_align(&mut self, align: TextAlign) {
        self.mutate_active_type(|sp| sp.align = align);
    }

    pub fn set_active_blend(&mut self, mode: BlendMode) {
        let idx = self.session().active_layer_idx();
        self.session_mut().push_history("Blend Mode");
        if let Some(l) = self.session_mut().doc.layers.get_mut(idx) {
            l.blend = mode;
        }
        self.recomposite();
    }

    pub fn swap_fg_bg(&mut self) {
        let s = self.session_mut();
        std::mem::swap(&mut s.foreground, &mut s.background);
    }

    pub fn reset_fg_bg(&mut self) {
        let s = self.session_mut();
        s.foreground = Rgba8::white();
        s.background = Rgba8::black();
    }

    pub fn current_brush_params(&self) -> BrushParams {
        let (mode, hardness) = match self.tool {
            Tool::Pencil => (BrushMode::Pencil, 100),
            Tool::Eraser => (BrushMode::Eraser, self.brush_hardness),
            Tool::Dodge => (BrushMode::Dodge, self.brush_hardness),
            Tool::Burn => (BrushMode::Burn, self.brush_hardness),
            _ => (BrushMode::Brush, self.brush_hardness),
        };
        BrushParams {
            mode,
            radius: self.brush_radius,
            hardness,
            opacity: self.brush_opacity,
            flow: 255,
            color: self.session().foreground,
            spacing_pct: if self.tool == Tool::Pencil { 10 } else { 20 },
        }
    }

    pub fn apply_crop(&mut self) {
        if let Some([x, y, w, h]) = self.crop_rect.take() {
            let _ = self.session_mut().dispatch("image.crop", &json!({"x": x, "y": y, "w": w, "h": h}));
            self.recomposite();
            self.toast(format!("Cropped to {}×{}", self.session().doc.w, self.session().doc.h), false);
        }
    }

    pub fn apply_hex_edit(&mut self) {
        if let Some(c) = parse_hex_color(&self.hex_edit.text) {
            self.set_active_color(c);
            self.toast("Updated color", false);
        } else {
            self.toast("Invalid hex (use #RRGGBB)", true);
        }
    }

    pub fn preview_curves_spline(&mut self) {
        let Some(ref bk) = self.curves_backup else { return; };
        let backup = bk.clone_doc();
        let luts = [
            rattlecraft_engine::pro_tools::build_curves_lut(&self.session().curves_pts[0]),
            rattlecraft_engine::pro_tools::build_curves_lut(&self.session().curves_pts[1]),
            rattlecraft_engine::pro_tools::build_curves_lut(&self.session().curves_pts[2]),
            rattlecraft_engine::pro_tools::build_curves_lut(&self.session().curves_pts[3]),
        ];
        self.session_mut().doc = backup;
        let idx = self.session().active_layer_idx();
        let has_sel = self.session().doc.has_selection;
        let sel = self.session().doc.selection.clone_mask();
        if let Some(l) = self.session_mut().doc.layers.get_mut(idx) {
            if l.has_pixels {
                rattlecraft_engine::pro_tools::apply_curves_luts(&mut l.pixels, &luts, has_sel, &sel);
            }
        }
        self.recomposite();
    }

    pub fn commit_curves_spline(&mut self) {
        if let Some(bk) = self.curves_backup.take() {
            let modified = self.session().doc.clone_doc();
            self.session_mut().doc = bk;
            self.session_mut().push_history("Curves Spline");
            self.session_mut().doc = modified;
            self.recomposite();
            self.toast("Applied Curves Spline", false);
        }
        self.modal = None;
    }

    pub fn cancel_curves_spline(&mut self) {
        if let Some(bk) = self.curves_backup.take() {
            self.session_mut().doc = bk;
            self.recomposite();
        }
        self.modal = None;
    }

    pub fn preview_free_transform(&mut self) {
        if let Some(ref bk) = self.tf_backup {
            let orig = bk.clone_doc();
            let tf = self.tf_active;
            let idx = self.session().active_layer_idx();
            let (dw, dh) = (orig.w, orig.h);
            self.session_mut().doc = orig;
            if let Some(l) = self.session_mut().doc.layers.get_mut(idx) {
                if l.has_pixels {
                    l.pixels = rattlecraft_engine::pro_tools::apply_free_transform(&l.pixels, dw, dh, tf);
                    l.offset_x = 0;
                    l.offset_y = 0;
                }
            }
            self.recomposite();
        }
    }

    pub fn commit_free_transform(&mut self) {
        if let Some(bk) = self.tf_backup.take() {
            let modified = self.session().doc.clone_doc();
            self.session_mut().doc = bk;
            self.session_mut().push_history("Free Transform");
            self.session_mut().doc = modified;
            self.tf_active = TransformParams::default();
            self.tool = Tool::Move;
            self.recomposite();
            self.toast("Applied Free Transform", false);
        } else {
            let tf = self.tf_active;
            self.session_mut().apply_transform_to_active(tf);
            self.tf_active = TransformParams::default();
            self.tool = Tool::Move;
            self.recomposite();
            self.toast("Applied Free Transform", false);
        }
    }

    pub fn cancel_free_transform(&mut self) {
        if let Some(bk) = self.tf_backup.take() {
            self.session_mut().doc = bk;
            self.recomposite();
        }
        self.tf_active = TransformParams::default();
        self.tool = Tool::Move;
    }

    pub fn execute_print_pdf(&mut self) {
        let p = self.print_path_edit.text.clone();
        match self.session().export_pdf_print(&p) {
            Ok(bytes) => {
                self.toast(format!("Exported Print PDF ({:.1} KB) → {p}", bytes as f32 / 1024.0), false);
                self.modal = None;
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub fn execute_open_raw(&mut self) {
        let p = self.raw_path_edit.text.clone();
        let ev = self.raw_ev_tenths as f32 / 10.0;
        let warmth = self.raw_warmth_tenths as f32 / 10.0;
        match self.session_mut().dispatch("file.openRaw", &json!({"path": p, "ev": ev, "warmth": warmth})) {
            Ok(_) => {
                self.modal = None;
                self.recomposite();
                self.toast(format!("Opened RAW {p}"), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub fn open_layer_style(&mut self) {
        self.layer_style_backup = Some(self.session().doc.clone_doc());
        self.modal = Some(ActiveModal::LayerStyle);
    }

    pub fn commit_layer_style(&mut self) {
        if let Some(bk) = self.layer_style_backup.take() {
            let modified = self.session().doc.clone_doc();
            self.session_mut().doc = bk;
            self.session_mut().push_history("Layer Style (fx)");
            self.session_mut().doc = modified;
            self.recomposite();
            self.toast("Applied Layer Style (fx)", false);
        }
        self.modal = None;
    }

    pub fn cancel_layer_style(&mut self) {
        if let Some(bk) = self.layer_style_backup.take() {
            self.session_mut().doc = bk;
            self.recomposite();
        }
        self.modal = None;
    }

    pub fn open_liquify(&mut self) {
        let flat = self.session().composite_rgba();
        self.liquify_orig = Some(flat.clone_surface());
        self.liquify_pixels = Pixels::from_rgba(flat.w, flat.h, flat.data.clone());
        self.liquify_surf = Some(flat);
        self.liquify_drag_last = None;
        self.modal = Some(ActiveModal::Liquify);
    }

    pub fn liquify_stroke_at(&mut self, ax_norm: f32, ay_norm: f32, bx_norm: f32, by_norm: f32) {
        let mode = self.liquify_mode;
        let radius = self.liquify_radius;
        let strength = self.liquify_strength;
        if let (Some(surf), Some(orig)) = (self.liquify_surf.as_mut(), self.liquify_orig.as_ref()) {
            let (w, h) = (surf.w as f32, surf.h as f32);
            rattlecraft_engine::studio_fx::liquify_brush_stroke(
                surf,
                orig,
                ax_norm * w,
                ay_norm * h,
                bx_norm * w,
                by_norm * h,
                radius,
                strength,
                mode,
            );
            self.liquify_pixels = Pixels::from_rgba(surf.w, surf.h, surf.data.clone());
        }
    }

    pub fn reset_liquify(&mut self) {
        if let Some(orig) = self.liquify_orig.as_ref() {
            let s = orig.clone_surface();
            self.liquify_pixels = Pixels::from_rgba(s.w, s.h, s.data.clone());
            self.liquify_surf = Some(s);
        }
    }

    pub fn commit_liquify(&mut self) {
        if let Some(surf) = self.liquify_surf.take() {
            self.session_mut().push_history("Liquify");
            let idx = self.session().active_layer_idx();
            let nid = self.session().doc.next_layer_id;
            if self.session().doc.layers.get(idx).map_or(false, |l| l.has_pixels) {
                self.session_mut().doc.layers[idx].pixels = surf;
                self.session_mut().doc.layers[idx].offset_x = 0;
                self.session_mut().doc.layers[idx].offset_y = 0;
            } else {
                let mut l = rattlecraft_engine::doc::Layer::new_raster(nid, b"Liquified", 1, 1, Rgba8::transparent());
                l.pixels = surf;
                l.has_pixels = true;
                self.session_mut().doc.add_layer(l);
            }
            self.recomposite();
            self.toast("Applied Liquify mesh", false);
        }
        self.liquify_orig = None;
        self.liquify_drag_last = None;
        self.modal = None;
    }

    pub fn cancel_liquify(&mut self) {
        self.liquify_surf = None;
        self.liquify_orig = None;
        self.liquify_drag_last = None;
        self.modal = None;
    }

    pub fn open_color_range(&mut self) {
        self.modal = Some(ActiveModal::ColorRange);
        self.refresh_color_range_preview();
    }

    pub fn refresh_color_range_preview(&mut self) {
        let flat = self.session().composite_rgba();
        let mask = rattlecraft_engine::studio_fx::color_range_mask(&flat, self.cr_target, self.cr_fuzziness, self.cr_invert);
        let mut rgba = Vec::with_capacity((mask.w * mask.h * 4) as usize);
        for &m in &mask.data {
            rgba.extend_from_slice(&[m, m, m, 255]);
        }
        self.cr_preview_pixels = Pixels::from_rgba(mask.w, mask.h, rgba);
    }

    pub fn apply_color_range(&mut self) {
        let flat = self.session().composite_rgba();
        let mask = rattlecraft_engine::studio_fx::color_range_mask(&flat, self.cr_target, self.cr_fuzziness, self.cr_invert);
        self.session_mut().push_history("Color Range");
        self.session_mut().doc.selection = mask;
        self.session_mut().doc.has_selection = true;
        self.modal = None;
        self.recomposite();
        self.toast("Applied Color Range selection", false);
    }

    pub fn open_color_picker(&mut self, for_bg: bool) {
        self.cp_for_bg = for_bg;
        let cur = if for_bg { self.session().background } else { self.session().foreground };
        let (h, s, v) = rattlecraft_engine::studio_fx::rgba_to_hsv(cur);
        self.cp_hue = h;
        self.cp_sat = s;
        self.cp_val = v;
        let hue_rgba = rattlecraft_engine::studio_fx::render_hue_bar_rgba(24, 240);
        self.cp_hue_pixels = Pixels::from_rgba(24, 240, hue_rgba);
        self.refresh_color_picker_sv();
        self.modal = Some(ActiveModal::ColorPicker);
    }

    pub fn refresh_color_picker_sv(&mut self) {
        let sv = rattlecraft_engine::studio_fx::render_sv_square_rgba(self.cp_hue, 128);
        self.cp_sv_pixels = Pixels::from_rgba(128, 128, sv);
    }

    pub fn apply_color_picker(&mut self) {
        let c = rattlecraft_engine::studio_fx::hsv_to_rgba(self.cp_hue, self.cp_sat, self.cp_val);
        self.edit_bg_color = self.cp_for_bg;
        self.set_active_color(c);
        self.modal = None;
        self.toast(format!("Picked #{:02X}{:02X}{:02X}", c.r, c.g, c.b), false);
    }

    #[allow(dead_code)]
    pub fn snap_doc_coord(&self, x: i32, y: i32) -> (i32, i32) {
        if !self.snap_enabled {
            return (x, y);
        }
        let mut sx = x;
        let mut sy = y;
        let thresh = 8;
        for g in &self.session().doc.guides {
            if g.horizontal && (y - g.pos_px).abs() <= thresh {
                sy = g.pos_px;
            } else if !g.horizontal && (x - g.pos_px).abs() <= thresh {
                sx = g.pos_px;
            }
        }
        if self.show_grid {
            let gx = ((x + 16) / 32) * 32;
            let gy = ((y + 16) / 32) * 32;
            if (x - gx).abs() <= thresh { sx = gx; }
            if (y - gy).abs() <= thresh { sy = gy; }
        }
        (sx, sy)
    }

    fn preview_thumb(src: &rattlecraft_engine::raster::Surface, max_dim: u32) -> rattlecraft_engine::raster::Surface {
        if src.w <= max_dim && src.h <= max_dim {
            return src.clone_surface();
        }
        let scale = (max_dim as f32) / src.w.max(src.h).max(1) as f32;
        let nw = (src.w as f32 * scale).round().max(16.0) as u32;
        let nh = (src.h as f32 * scale).round().max(16.0) as u32;
        src.resample_bilinear(nw, nh)
    }

    // ---- Content-Aware Fill ----
    pub fn open_content_aware_fill(&mut self) {
        let src = self.session().active_or_composite_surface();
        self.caf_orig = Some(Self::preview_thumb(&src, 420));
        self.modal = Some(ActiveModal::ContentAwareFill);
        self.refresh_caf_preview();
    }

    pub fn refresh_caf_preview(&mut self) {
        let Some(orig) = self.caf_orig.as_ref() else { return; };
        let sess = self.session();
        let mask = if sess.doc.has_selection && sess.doc.selection.w == sess.doc.w && sess.doc.selection.h == sess.doc.h {
            // Resample selection mask to preview size
            let mut m = rattlecraft_engine::raster::Mask8::new(orig.w, orig.h, 0);
            for y in 0..orig.h {
                let sy = ((y as u64 * sess.doc.h as u64) / orig.h.max(1) as u64) as u32;
                for x in 0..orig.w {
                    let sx = ((x as u64 * sess.doc.w as u64) / orig.w.max(1) as u64) as u32;
                    m.set(x, y, sess.doc.selection.get(sx, sy));
                }
            }
            m
        } else {
            let mut m = rattlecraft_engine::raster::Mask8::new(orig.w, orig.h, 0);
            let x0 = (orig.w as f32 * 0.36) as u32;
            let x1 = (orig.w as f32 * 0.64) as u32;
            let y0 = (orig.h as f32 * 0.36) as u32;
            let y1 = (orig.h as f32 * 0.64) as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    m.set(x, y, 255);
                }
            }
            m
        };
        let filled = rattlecraft_engine::studio_pro2::content_aware_fill(orig, &mask, self.caf_params);
        self.caf_preview_pixels = Pixels::from_rgba(filled.w, filled.h, filled.data);
    }

    pub fn apply_caf_modal(&mut self) {
        let p = self.caf_params;
        self.session_mut().apply_content_aware_fill(p);
        self.caf_orig = None;
        self.modal = None;
        self.recomposite();
        self.toast(format!("Content-Aware Fill ({})", p.mode.label()), false);
    }

    pub fn cancel_caf_modal(&mut self) {
        self.caf_orig = None;
        self.modal = None;
    }

    // ---- Perspective Warp / Vanishing Point ----
    pub fn open_perspective_warp(&mut self) {
        let src = self.session().composite_rgba();
        self.pw_orig = Some(Self::preview_thumb(&src, 420));
        self.pw_quad = rattlecraft_engine::studio_pro2::PerspectiveQuad::default();
        self.pw_drag_corner = None;
        self.modal = Some(ActiveModal::PerspectiveWarp);
        self.refresh_pw_preview();
    }

    pub fn refresh_pw_preview(&mut self) {
        let Some(orig) = self.pw_orig.as_ref() else { return; };
        let warped = rattlecraft_engine::studio_pro2::apply_perspective_warp(orig, &self.pw_quad);
        self.pw_preview_pixels = Pixels::from_rgba(warped.w, warped.h, warped.data);
    }

    pub fn apply_perspective_warp_modal(&mut self) {
        let quad = self.pw_quad;
        self.session_mut().push_history("Perspective Warp");
        let full = self.session().composite_rgba();
        let warped = rattlecraft_engine::studio_pro2::apply_perspective_warp(&full, &quad);
        self.session_mut().replace_or_add_raster_pixels("Perspective Warped", warped);
        self.pw_orig = None;
        self.pw_drag_corner = None;
        self.modal = None;
        self.recomposite();
        self.toast("Applied Perspective Warp homography", false);
    }

    pub fn cancel_perspective_warp_modal(&mut self) {
        self.pw_orig = None;
        self.pw_drag_corner = None;
        self.modal = None;
    }

    // ---- Puppet Warp ----
    pub fn open_puppet_warp(&mut self) {
        let src = self.session().composite_rgba();
        self.pup_orig = Some(Self::preview_thumb(&src, 384));
        if self.pup_pins.is_empty() {
            self.pup_pins = vec![
                rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.22, rest_y: 0.72, cur_x: 0.22, cur_y: 0.72, locked: true },
                rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.78, rest_y: 0.72, cur_x: 0.78, cur_y: 0.72, locked: true },
                rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.50, rest_y: 0.30, cur_x: 0.50, cur_y: 0.30, locked: false },
            ];
        }
        self.pup_drag_idx = None;
        self.modal = Some(ActiveModal::PuppetWarp);
        self.refresh_puppet_preview();
    }

    pub fn refresh_puppet_preview(&mut self) {
        let Some(orig) = self.pup_orig.as_ref() else { return; };
        let warped = rattlecraft_engine::studio_pro2::apply_puppet_warp(orig, &self.pup_pins, self.pup_rigidity);
        self.pup_preview_pixels = Pixels::from_rgba(warped.w, warped.h, warped.data);
    }

    pub fn apply_puppet_warp_modal(&mut self) {
        let pins = self.pup_pins.clone();
        let rig = self.pup_rigidity;
        self.session_mut().push_history("Puppet Warp");
        let full = self.session().composite_rgba();
        let warped = rattlecraft_engine::studio_pro2::apply_puppet_warp(&full, &pins, rig);
        self.session_mut().replace_or_add_raster_pixels("Puppet Warped", warped);
        self.pup_orig = None;
        self.pup_drag_idx = None;
        self.modal = None;
        self.recomposite();
        self.toast(format!("Applied Puppet Warp ({} pins)", pins.len()), false);
    }

    pub fn cancel_puppet_warp_modal(&mut self) {
        self.pup_orig = None;
        self.pup_drag_idx = None;
        self.modal = None;
    }

    // ---- Camera Raw Filter ----
    pub fn open_camera_raw(&mut self) {
        let src = self.session().active_or_composite_surface();
        self.acr_orig = Some(Self::preview_thumb(&src, 420));
        self.acr_compare = false;
        self.modal = Some(ActiveModal::CameraRaw);
        self.refresh_acr_preview();
    }

    pub fn refresh_acr_preview(&mut self) {
        let Some(orig) = self.acr_orig.as_ref() else { return; };
        let out = if self.acr_compare {
            orig.clone_surface()
        } else {
            rattlecraft_engine::studio_pro2::apply_camera_raw(orig, &self.acr_params)
        };
        self.acr_hist = compute_histogram(&out);
        self.acr_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
    }

    pub fn apply_camera_raw_modal(&mut self) {
        let p = self.acr_params;
        self.session_mut().push_history("Camera Raw Filter");
        let full = self.session().active_or_composite_surface();
        let graded = rattlecraft_engine::studio_pro2::apply_camera_raw(&full, &p);
        self.session_mut().replace_or_add_raster_pixels("Camera Raw", graded);
        self.acr_orig = None;
        self.modal = None;
        self.recomposite();
        self.toast("Applied Camera Raw Filter", false);
    }

    pub fn cancel_camera_raw_modal(&mut self) {
        self.acr_orig = None;
        self.modal = None;
    }

    // ---- Multi-Stop Gradient Map Editor ----
    pub fn open_gradient_map_dialog(&mut self) {
        let src = self.session().composite_rgba();
        self.gm_orig = Some(Self::preview_thumb(&src, 384));
        if self.gm_stops.len() < 2 {
            self.gm_stops = rattlecraft_engine::studio_pro2::gradient_map_palettes()[0].stops.clone();
        }
        self.gm_selected = self.gm_selected.min(self.gm_stops.len().saturating_sub(1));
        self.modal = Some(ActiveModal::GradientMapDialog);
        self.refresh_gm_preview();
    }

    pub fn refresh_gm_preview(&mut self) {
        let bar = rattlecraft_engine::studio_pro2::render_gradient_bar_rgba(&self.gm_stops, 320, 26);
        self.gm_bar_pixels = Pixels::from_rgba(320, 26, bar);
        if let Some(orig) = self.gm_orig.as_ref() {
            let mapped = rattlecraft_engine::studio_pro2::apply_gradient_map_stops(orig, &self.gm_stops);
            self.gm_preview_pixels = Pixels::from_rgba(mapped.w, mapped.h, mapped.data);
        }
    }

    pub fn apply_gm_modal(&mut self, as_layer: bool) {
        let mut sorted = self.gm_stops.clone();
        sorted.sort_by_key(|s| s.pos);
        if as_layer {
            let dark = sorted.first().map(|s| s.color).unwrap_or(Rgba8::black());
            let light = sorted.last().map(|s| s.color).unwrap_or(Rgba8::white());
            self.session_mut().push_history("Gradient Map Layer");
            let nid = self.session().doc.next_layer_id;
            let l = rattlecraft_engine::doc::Layer::new_adjustment(nid, b"Gradient Map", AdjustmentParams::GradientMap { dark, light });
            self.session_mut().doc.add_layer(l);
            // Also attach exact multi-stop LUT look if > 2 stops by baking a subtle raster option on demand
            self.toast("Added Gradient Map adjustment layer", false);
        } else {
            self.session_mut().push_history("Gradient Map");
            let full = self.session().active_or_composite_surface();
            let mapped = rattlecraft_engine::studio_pro2::apply_gradient_map_stops(&full, &sorted);
            self.session_mut().replace_or_add_raster_pixels("Gradient Map", mapped);
            self.toast("Baked multi-stop Gradient Map", false);
        }
        self.gm_orig = None;
        self.modal = None;
        self.recomposite();
    }

    pub fn cancel_gm_modal(&mut self) {
        self.gm_orig = None;
        self.modal = None;
    }

    // ---- Selective Color 9-Range Editor ----
    pub fn open_selective_color_dialog(&mut self) {
        let src = self.session().composite_rgba();
        self.sc_orig = Some(Self::preview_thumb(&src, 384));
        self.modal = Some(ActiveModal::SelectiveColorDialog);
        self.refresh_sc_preview();
    }

    pub fn refresh_sc_preview(&mut self) {
        if let Some(orig) = self.sc_orig.as_ref() {
            let out = rattlecraft_engine::studio_pro2::apply_selective_color_9(orig, &self.sc_state);
            self.sc_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
        }
    }

    pub fn apply_sc_modal(&mut self) {
        let st = self.sc_state;
        self.session_mut().push_history("Selective Color (9 Ranges)");
        let full = self.session().active_or_composite_surface();
        let out = rattlecraft_engine::studio_pro2::apply_selective_color_9(&full, &st);
        self.session_mut().replace_or_add_raster_pixels("Selective Color", out);
        self.sc_orig = None;
        self.modal = None;
        self.recomposite();
        self.toast("Applied 9-range Selective Color", false);
    }

    pub fn cancel_sc_modal(&mut self) {
        self.sc_orig = None;
        self.modal = None;
    }

    // ---- Phase 1: Select & Mask Workspace ----
    pub fn open_select_mask(&mut self) {
        self.modal = Some(ActiveModal::SelectAndMask);
        self.refresh_sm_preview();
    }

    pub fn refresh_sm_preview(&mut self) {
        let src = Self::preview_thumb(&self.session().composite_rgba(), 420);
        let sess = self.session();
        let mut m = rattlecraft_engine::raster::Mask8::new(src.w, src.h, 0);
        if sess.doc.has_selection {
            for y in 0..src.h {
                let sy = ((y as u64 * sess.doc.h as u64) / src.h.max(1) as u64) as u32;
                for x in 0..src.w {
                    let sx = ((x as u64 * sess.doc.w as u64) / src.w.max(1) as u64) as u32;
                    m.set(x, y, sess.doc.selection.get(sx, sy));
                }
            }
        } else {
            for y in (src.h / 5)..(src.h * 4 / 5) {
                for x in (src.w / 4)..(src.w * 3 / 4) {
                    m.set(x, y, 255);
                }
            }
        }
        let refined = rattlecraft_engine::studio_pro3::refine_selection_mask(&m, self.sm_params);
        let prev = rattlecraft_engine::studio_pro3::render_select_mask_preview(&src, &refined, self.sm_params);
        self.sm_preview_pixels = Pixels::from_rgba(prev.w, prev.h, prev.data);
    }

    pub fn apply_sm_modal(&mut self) {
        let p = self.sm_params;
        self.session_mut().push_history("Select and Mask");
        let (w, h) = (self.session().doc.w, self.session().doc.h);
        if !self.session().doc.has_selection {
            let mut m = rattlecraft_engine::raster::Mask8::new(w, h, 0);
            for y in (h / 5)..(h * 4 / 5) {
                for x in (w / 4)..(w * 3 / 4) { m.set(x, y, 255); }
            }
            self.session_mut().doc.selection = m;
            self.session_mut().doc.has_selection = true;
        }
        let refined = rattlecraft_engine::studio_pro3::refine_selection_mask(&self.session().doc.selection, p);
        self.session_mut().doc.selection = refined;
        self.modal = None;
        self.recomposite();
        self.toast("Applied Select & Mask refinement", false);
    }

    // ---- Phase 3: 4×4 Bicubic Warp Cage ----
    pub fn open_warp_cage(&mut self) {
        self.wc_cage = rattlecraft_engine::studio_pro3::WarpCage::default();
        self.wc_drag = None;
        self.modal = Some(ActiveModal::WarpCage);
        self.refresh_wc_preview();
    }

    pub fn refresh_wc_preview(&mut self) {
        let src = Self::preview_thumb(&self.session().composite_rgba(), 400);
        let out = rattlecraft_engine::studio_pro3::apply_warp_cage(&src, &self.wc_cage);
        self.wc_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
    }

    pub fn apply_wc_modal(&mut self) {
        let cage = self.wc_cage;
        self.session_mut().push_history("Warp Cage");
        let full = self.session().composite_rgba();
        let warped = rattlecraft_engine::studio_pro3::apply_warp_cage(&full, &cage);
        self.session_mut().replace_or_add_raster_pixels("Warped", warped);
        self.modal = None;
        self.recomposite();
        self.toast("Applied 4×4 Warp Cage", false);
    }

    // ---- Phase 3: Blur & Lens Gallery ----
    pub fn open_blur_gallery(&mut self) {
        self.modal = Some(ActiveModal::BlurGallery);
        self.refresh_bg_preview();
    }

    pub fn refresh_bg_preview(&mut self) {
        let src = Self::preview_thumb(&self.session().active_or_composite_surface(), 384);
        let out = rattlecraft_engine::studio_pro3::apply_blur_gallery(&src, self.bg_mode, self.bg_amount, self.bg_focus_pct);
        self.bg_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
    }

    pub fn apply_bg_modal(&mut self) {
        let (mode, amt, fp) = (self.bg_mode, self.bg_amount, self.bg_focus_pct);
        self.session_mut().push_history("Blur Gallery");
        let full = self.session().active_or_composite_surface();
        let out = rattlecraft_engine::studio_pro3::apply_blur_gallery(&full, mode, amt, fp);
        self.session_mut().replace_or_add_raster_pixels("Blur Gallery", out);
        self.modal = None;
        self.recomposite();
        self.toast(format!("Applied {}", mode.label()), false);
    }

    // ---- Phase 3: Color Lab (.cube 3D LUT / Soft-Proof / Replace Color) ----
    pub fn open_color_lab(&mut self) {
        self.modal = Some(ActiveModal::ColorLab);
        self.refresh_cl_preview();
    }

    pub fn refresh_cl_preview(&mut self) {
        let mut src = Self::preview_thumb(&self.session().composite_rgba(), 384);
        let lut = rattlecraft_engine::studio_pro3::Lut3D::preset(&self.session().lut_preset);
        src = rattlecraft_engine::studio_pro3::apply_lut3d(&src, &lut);
        if self.cl_hue_shift != 0 {
            let fg = self.session().foreground;
            src = rattlecraft_engine::studio_pro3::replace_color_shift(&src, fg, 90, self.cl_hue_shift, 0);
        }
        self.cl_preview_pixels = Pixels::from_rgba(src.w, src.h, src.data);
    }

    pub fn apply_cl_lut(&mut self) {
        let lut = rattlecraft_engine::studio_pro3::Lut3D::preset(&self.session().lut_preset);
        self.session_mut().push_history("Apply 3D LUT");
        let full = self.session().active_or_composite_surface();
        let mut out = rattlecraft_engine::studio_pro3::apply_lut3d(&full, &lut);
        if self.cl_hue_shift != 0 {
            let fg = self.session().foreground;
            out = rattlecraft_engine::studio_pro3::replace_color_shift(&out, fg, 90, self.cl_hue_shift, 0);
        }
        self.session_mut().replace_or_add_raster_pixels("LUT Grade", out);
        self.modal = None;
        self.recomposite();
        self.toast(format!("Applied 3D LUT: {}", lut.title), false);
    }

    pub fn export_active_cube(&mut self) {
        let lut = rattlecraft_engine::studio_pro3::Lut3D::preset(&self.session().lut_preset);
        let path = format!("/tmp/{}.cube", lut.title.replace(' ', "_").replace('&', "and"));
        match std::fs::write(&path, lut.export_cube()) {
            Ok(_) => self.toast(format!("Exported {path}"), false),
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    pub fn cycle_workspace_preset(&mut self) {
        self.workspace_preset = (self.workspace_preset + 1) % 4;
        self.right_tab = match self.workspace_preset {
            0 => RightTab::Props,     // Essentials
            1 => RightTab::Histogram, // Photography
            2 => RightTab::Brushes,   // Painting
            _ => RightTab::Paths,     // Vector/Type
        };
        let nm = ["Essentials", "Photography", "Painting", "Vector"][self.workspace_preset as usize];
        self.toast(format!("Workspace: {nm}"), false);
    }

    // ---- Studio v4: Timed Crash-Recovery Autosave ----
    pub fn maybe_autosave(&mut self) {
        if self.headless || !self.session().dirty {
            return;
        }
        if self.last_autosave.elapsed().as_secs() >= self.autosave_interval_s {
            let session = self.session();
            let request = SaveRequest { ext: "rcraft", quality: 100, scale_pct: 100, params: &Value::Null };
            let written = session.encode_document(&request).and_then(|b| session.io.write(&session.autosave_path, &b));
            if written.is_ok() {
                self.last_autosave = Instant::now();
            }
        }
    }

    // ---- Studio v4: Video / GIF Animation Timeline ----
    pub fn open_timeline(&mut self) {
        self.gif_path_edit = TextEdit::new(&self.session().timeline.out_path);
        self.modal = Some(ActiveModal::Timeline);
        self.refresh_tl_preview();
    }

    pub fn refresh_tl_preview(&mut self) {
        let sess = self.session();
        let tl = &sess.timeline;
        let idx = tl.active_frame.min(tl.frames.len().saturating_sub(1));
        let mut d = sess.doc.clone_doc();
        if let Some(fr) = tl.frames.get(idx) {
            let n_layers = d.layers.len();
            for (i, l) in d.layers.iter_mut().enumerate() {
                if let Some(&vis) = fr.layer_vis.get(i) {
                    l.flags.visible = vis;
                }
                if i + 1 == n_layers || l.kind == LayerKind::Text {
                    l.offset_y += fr.offset_y;
                }
            }
            let flat = rattlecraft_engine::studio_pro3::composite_document_fast(
                &d,
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
            );
            let mut thumb = Self::preview_thumb(&flat, 410);
            if fr.opacity_pct < 100 {
                let op = fr.opacity_pct as u32;
                for px in thumb.data.chunks_exact_mut(4) {
                    px[3] = ((px[3] as u32 * op) / 100) as u8;
                }
            }
            self.tl_preview_pixels = Pixels::from_rgba(thumb.w, thumb.h, thumb.data);
        }
    }

    // ---- Studio v4: 3D Scene & Mesh Studio ----
    pub fn open_studio_3d(&mut self) {
        self.modal = Some(ActiveModal::Studio3d);
        self.refresh_s3d_preview();
    }

    pub fn refresh_s3d_preview(&mut self) {
        let tex = Self::preview_thumb(&self.session().composite_rgba(), 256);
        let st = self.session().scene_3d;
        let out = rattlecraft_engine::studio_pro4::render_3d_scene(&tex, 416, 280, &st);
        self.s3d_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
    }

    pub fn apply_s3d_stamp(&mut self) {
        let tex = self.session().composite_rgba();
        let (w, h) = (self.session().doc.w, self.session().doc.h);
        let st = self.session().scene_3d;
        let rendered = rattlecraft_engine::studio_pro4::render_3d_scene(&tex, w, h, &st);
        self.session_mut().push_history("Stamp 3D Layer");
        let nid = self.session().doc.next_layer_id;
        let mut l = rattlecraft_engine::doc::Layer::new_raster(
            nid,
            format!("3D {}", st.mesh.label()).as_bytes(),
            1,
            1,
            Rgba8::transparent(),
        );
        l.pixels = rendered;
        l.has_pixels = true;
        self.session_mut().doc.add_layer(l);
        self.session_mut().dirty = true;
        self.modal = None;
        self.recomposite();
        self.toast(format!("Stamped 3D {} layer", st.mesh.label()), false);
    }

    // ---- Studio v4: Local On-Device AI / Compute Studio ----
    pub fn open_ai_studio(&mut self) {
        self.modal = Some(ActiveModal::AiStudio);
        self.refresh_ai_preview();
    }

    pub fn refresh_ai_preview(&mut self) {
        let src = Self::preview_thumb(&self.session().composite_rgba(), 320);
        let out = match self.ai_preview_mode.as_str() {
            "subject" => {
                let m = rattlecraft_engine::studio_pro4::ai_auto_subject_mask(&src);
                let mut vis = src.clone_surface();
                for y in 0..vis.h {
                    for x in 0..vis.w {
                        let a = m.get(x, y);
                        let p = vis.get_pixel(x, y);
                        let tint = 255u8.saturating_sub(a) / 2;
                        vis.set_pixel(
                            x,
                            y,
                            Rgba8::new(
                                rattlecraft_engine::color::lerp_u8(p.r, 56, tint / 2),
                                rattlecraft_engine::color::lerp_u8(p.g, 189, tint / 2),
                                rattlecraft_engine::color::lerp_u8(p.b, 248, tint),
                                255,
                            ),
                        );
                    }
                }
                vis
            }
            "superres" => rattlecraft_engine::studio_pro4::ai_super_res_2x(&src),
            "denoise" => rattlecraft_engine::studio_pro4::ai_denoise_bilateral(&src, self.ai_denoise_str),
            _ => rattlecraft_engine::studio_pro4::ai_generative_expand(&src, self.ai_expand_pct),
        };
        let thumb = Self::preview_thumb(&out, 400);
        self.ai_preview_pixels = Pixels::from_rgba(thumb.w, thumb.h, thumb.data);
    }

    // ---- Studio v4: Sandboxed Pixel-Shader Plugin VM Lab ----
    pub fn open_shader_lab(&mut self) {
        self.shader_edit = TextEdit::new(&self.session().shader_code);
        self.shader_err = None;
        self.modal = Some(ActiveModal::ShaderLab);
        self.refresh_sh_preview();
    }

    pub fn refresh_sh_preview(&mut self) {
        let src = Self::preview_thumb(&self.session().active_or_composite_surface(), 396);
        let code = self.shader_edit.text.clone();
        match rattlecraft_engine::studio_pro4::run_shader_vm(&src, &code) {
            Ok(out) => {
                self.shader_err = None;
                self.sh_preview_pixels = Pixels::from_rgba(out.w, out.h, out.data);
            }
            Err(e) => {
                self.shader_err = Some(e);
                self.sh_preview_pixels = Pixels::from_rgba(src.w, src.h, src.data);
            }
        }
    }
}
