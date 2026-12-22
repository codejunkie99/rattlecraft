//! Compiles a shader text and runs the program on an image.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use rayon::prelude::*;

use super::check::{Library, check};
use super::codegen::{PassCode, generate};
use super::diag::{Diagnostic, Report, Span, error_text};
use super::hir::*;
use super::image::{FloatImage, KernelData, View};
use super::legacy;
use super::lexer::MAX_SOURCE;
use super::lower::{LowerError, lower_pass, lower_values};
use super::parser::parse;
use super::vm::{Env, LANES, Regs, TooLong, ZERO, run};
use crate::rt_core::raster::Surface;
use crate::studio5::params::Unit;

/// The compiler uses recursion for nested code. This stack is large enough for its limits.
const STACK: usize = 128 * 1024 * 1024;
/// The largest number of steps in loops, for one batch of pixels and for the complete image.
const BATCH_STEPS: u64 = 4_000_000;
const TOTAL_STEPS: u64 = 20_000_000_000;
const MAX_MEMORY: usize = 2 << 30;
/// The largest distance from the center of a kernel.
const MAX_RADIUS: [i32; 2] = [512, 64];

static LIBRARY: LazyLock<Library> = LazyLock::new(|| {
    let source = include_str!("prelude.rcsl");
    let mut report = Report::new(source);
    let ast = parse(source, &mut report);
    let program = check(&ast, &Library::default(), &mut report);
    let mut lib = Library { functions: program.functions, ..Library::default() };
    for (i, f) in lib.functions.iter().enumerate() {
        lib.names.entry(f.name.clone()).or_default().push(i as u16);
    }
    lib
});

enum KernelCode {
    Table(usize, usize, PassCode),
    /// The code for the radius and the code for the weight.
    Formula(PassCode, PassCode),
}

/// A shader that is ready to run.
pub struct Shader {
    pub source: String,
    pub program: Program,
    passes: Vec<PassCode>,
    kernels: Vec<KernelCode>,
}

/// The result of the compiler. `shader` is empty if the text has an error.
#[derive(Clone, Default)]
pub struct Compiled {
    pub diagnostics: Vec<Diagnostic>,
    pub params: Vec<Param>,
    pub textures: Vec<Texture>,
    pub passes: Vec<String>,
    /// True for a program in the language of version 4.
    pub legacy: bool,
    pub shader: Option<Arc<Shader>>,
}

impl Compiled {
    /// The shader, or all errors as one text.
    pub fn ready(&self) -> Result<Arc<Shader>, String> {
        self.shader.clone().ok_or_else(|| error_text(&self.diagnostics))
    }
}

/// Compiles a program in the new language or in the language of version 4.
pub fn compile(source: &str) -> Compiled {
    if source.len() > MAX_SOURCE {
        let mut r = Report::new("");
        r.error("too-complex", Span::default(), format!("The text has more than {} KB.", MAX_SOURCE / 1024), "");
        return Compiled { diagnostics: r.finish(), ..Compiled::default() };
    }
    let work = || match legacy::translate(source) {
        legacy::Kind::New => compile_text(source),
        legacy::Kind::Old(text) => {
            let mut c = compile_text(&text);
            // The warnings are about names that the translation adds.
            c.diagnostics.retain(Diagnostic::is_error);
            Compiled { legacy: true, ..c }
        }
        legacy::Kind::Wrong(diagnostics) => Compiled { diagnostics, legacy: true, ..Compiled::default() },
    };
    if crate::studio5::clock::IN_BROWSER {
        // A web page has one thread for the engine.
        return work();
    }
    let result = std::thread::scope(|s| {
        let thread = std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, work);
        thread.ok().and_then(|t| t.join().ok())
    });
    result.unwrap_or_else(|| {
        let mut r = Report::new("");
        r.error("internal", Span::default(), "The compiler could not start.", "");
        Compiled { diagnostics: r.finish(), ..Compiled::default() }
    })
}

fn compile_text(source: &str) -> Compiled {
    let lib = &*LIBRARY;
    let mut report = Report::new(source);
    let ast = parse(source, &mut report);
    let program = check(&ast, lib, &mut report);
    let mut out = Compiled {
        params: program.params.clone(),
        textures: program.textures.clone(),
        passes: program.passes.iter().map(|p| p.name.clone()).collect(),
        ..Compiled::default()
    };
    if !report.has_errors() {
        let mut passes = Vec::new();
        let mut kernels = Vec::new();
        for (i, p) in program.passes.iter().enumerate() {
            let code = lower_pass(&program, &lib.functions, i).and_then(|l| generate(l).map_err(|m| too_large(p.span, m)));
            match code {
                Ok(c) => passes.push(c),
                Err(e) => report.error(e.code, e.span, e.message, e.hint),
            }
        }
        for k in &program.kernels {
            match kernel_code(&program, k, &lib.functions) {
                Ok(c) => kernels.push(c),
                Err(e) => report.error(e.code, e.span, e.message, e.hint),
            }
        }
        if !report.has_errors() {
            out.shader = Some(Arc::new(Shader { source: source.into(), program, passes, kernels }));
        }
    }
    out.diagnostics = report.finish();
    out
}

fn too_large(span: Span, message: String) -> LowerError {
    LowerError { code: "too-complex", span, message, hint: "Split the work into more passes.".into() }
}

fn kernel_code(program: &Program, k: &Kernel, lib: &[Function]) -> Result<KernelCode, LowerError> {
    let code = |list: &[Expr]| lower_values(program, lib, list).and_then(|l| generate(l).map_err(|m| too_large(k.span, m)));
    Ok(match &k.shape {
        KernelShape::Table { w, h, weights } => KernelCode::Table(*w, *h, code(weights)?),
        KernelShape::Formula { radius, weight } => KernelCode::Formula(code(radius)?, code(std::slice::from_ref(weight))?),
    })
}

/// An image for a `texture` declaration.
#[derive(Clone)]
pub struct TextureInput {
    pub image: Arc<FloatImage>,
    /// The position in the texture of the first pixel of the input image.
    pub offset: [f32; 2],
}

/// The values that a program gets from outside.
#[derive(Clone)]
pub struct Inputs<'a> {
    pub params: Vec<[f32; 4]>,
    pub time: f32,
    pub seed: i32,
    pub foreground: [f32; 4],
    pub background: [f32; 4],
    pub origin: [f32; 2],
    pub pixel_scale: f32,
    pub textures: Vec<TextureInput>,
    pub cancel: Option<&'a AtomicBool>,
}

impl Inputs<'_> {
    pub fn new(shader: &Shader) -> Self {
        Self {
            params: shader.program.params.iter().map(|p| p.default).collect(),
            time: 0.0,
            seed: 0,
            foreground: [0.0, 0.0, 0.0, 1.0],
            background: [1.0; 4],
            origin: [0.0; 2],
            pixel_scale: 1.0,
            textures: Vec::new(),
            cancel: None,
        }
    }
}

struct Runner<'a> {
    shader: &'a Shader,
    inputs: &'a Inputs<'a>,
    src: &'a FloatImage,
    results: Vec<Option<FloatImage>>,
}

impl Runner<'_> {
    fn image(&self, i: Image) -> &FloatImage {
        static EMPTY: FloatImage = FloatImage { w: 0, h: 0, px: Vec::new(), opaque: false };
        match i {
            Image::Pass(p) => self.results.get(p as usize).and_then(Option::as_ref).unwrap_or(&EMPTY),
            Image::Texture(t) => self.inputs.textures.get(t as usize).map_or(&EMPTY, |t| &*t.image),
            _ => self.src,
        }
    }

    /// The bits of an input. `scale` is the size of the pass relative to the document.
    fn input(&self, i: Input, size: (usize, usize), scale: f32, kernel: (i32, i32)) -> u32 {
        let n = self.inputs;
        let f = match i {
            Input::CoordX | Input::CoordY => 0.5,
            Input::SizeX => size.0 as f32,
            Input::SizeY => size.1 as f32,
            Input::Time => n.time,
            Input::Seed => return n.seed as u32,
            Input::Foreground(c) => n.foreground[c as usize],
            Input::Background(c) => n.background[c as usize],
            Input::OriginX => n.origin[0],
            Input::OriginY => n.origin[1],
            Input::PixelScale => scale,
            Input::Param(p, c) => {
                let v = n.params.get(p as usize).map_or(0.0, |v| v[c as usize]);
                let param = &self.shader.program.params[p as usize];
                let v = if param.unit == Unit::Pixels { v * scale } else { v };
                match param.ty().kind() {
                    super::ops::Kind::I => return v.round() as i32 as u32,
                    super::ops::Kind::B => return if v != 0.0 { u32::MAX } else { 0 },
                    super::ops::Kind::F => v,
                }
            }
            // The size of a texture follows the scale of the pass, as the positions do.
            Input::ImageW(i) => self.image(i).w as f32 * if matches!(i, Image::Texture(_)) { scale } else { 1.0 },
            Input::ImageH(i) => self.image(i).h as f32 * if matches!(i, Image::Texture(_)) { scale } else { 1.0 },
            Input::KernelX => return kernel.0 as u32,
            Input::KernelY => return kernel.1 as u32,
        };
        (if f.is_finite() { f } else { 0.0 }).to_bits()
    }

    fn too_long(&self, code: &PassCode, e: TooLong) -> String {
        let at = code.loops.get(e.0).map_or(0, |l| l.1.start);
        let line = self.shader.source.get(..at).map_or(1, |s| s.matches('\n').count() + 1);
        format!("The shader stopped, because the loop in line {line} needs too many steps.")
    }

    /// Runs code without a pixel position.
    fn values(&self, code: &PassCode, size: (usize, usize), scale: f32, at: (i32, i32)) -> Result<Vec<u32>, String> {
        let mut regs = Regs::new(code);
        code.consts.iter().for_each(|(r, v)| regs.u[*r as usize] = *v);
        for (r, i) in &code.inputs {
            regs.u[*r as usize] = self.input(*i, size, scale, at);
        }
        let env = Env { code, views: &[], kernels: &[], limit: BATCH_STEPS };
        for list in [&code.setup, &code.row, &code.batch] {
            run(list, &mut regs, &env, 1).map_err(|e| self.too_long(code, e))?;
        }
        Ok(code.outputs.iter().map(|a| if a.uniform { regs.u[a.reg as usize] } else { regs.v[a.reg as usize].0[0] }).collect())
    }

    fn kernels(&self, size: (usize, usize), scale: f32) -> Result<Vec<KernelData>, String> {
        let mut out = Vec::new();
        for (code, k) in self.shader.kernels.iter().zip(&self.shader.program.kernels) {
            let (w, h, mut weights) = match code {
                KernelCode::Table(w, h, c) => (*w, *h, self.values(c, size, scale, (0, 0))?.into_iter().map(f32::from_bits).collect::<Vec<f32>>()),
                KernelCode::Formula(radius, weight) => {
                    let r: Vec<i32> = self.values(radius, size, scale, (0, 0))?.into_iter().map(|r| r as i32).collect();
                    let limit = MAX_RADIUS[(r.len() > 1) as usize];
                    if let Some(bad) = r.iter().find(|r| **r < 0 || **r > limit) {
                        return Err(format!("The kernel `{}` has the radius {bad}, but the radius must be from 0 to {limit}.", k.name));
                    }
                    let (rx, ry) = (r[0], r.get(1).copied().unwrap_or(0));
                    let mut list = Vec::new();
                    for y in -ry..=ry {
                        for x in -rx..=rx {
                            list.extend(self.values(weight, size, scale, (x, y))?.first().map(|b| f32::from_bits(*b)));
                        }
                    }
                    (rx as usize * 2 + 1, ry as usize * 2 + 1, list)
                }
            };
            if k.normalized {
                let sum: f64 = weights.iter().map(|w| *w as f64).sum();
                if sum.abs() < 1.0e-12 {
                    return Err(format!("The weights of the kernel `{}` have the sum 0, so it cannot be `normalized`.", k.name));
                }
                weights.iter_mut().for_each(|w| *w = (*w as f64 / sum) as f32);
            }
            out.push(KernelData { w, h, weights, normalized: k.normalized });
        }
        Ok(out)
    }

    fn pass(&self, index: usize, total: &AtomicU64) -> Result<FloatImage, String> {
        let (code, pass) = (&self.shader.passes[index], &self.shader.program.passes[index]);
        let part = |n: usize| if n == 0 { 0 } else { ((n as f32 * pass.scale).ceil() as usize).max(1) };
        let (w, h) = if pass.scale == 1.0 { (self.src.w, self.src.h) } else { (part(self.src.w), part(self.src.h)) };
        let scale = pass.scale * self.inputs.pixel_scale;
        let kernels = self.kernels((w, h), scale)?;
        let edge = pass.edge.unwrap_or(self.shader.program.edge);
        let views: Vec<View> = code
            .images
            .iter()
            .map(|i| {
                let image = self.image(*i);
                let data = matches!(i, Image::Pass(p) if self.shader.program.passes[*p as usize].data);
                match i {
                    Image::Texture(t) => {
                        let offset = self.inputs.textures.get(*t as usize).map_or([0.0; 2], |t| t.offset);
                        let edge = self.shader.program.textures[*t as usize].edge;
                        View { image, edge, scale: [1.0 / scale; 2], offset, data }
                    }
                    _ => {
                        let ratio = |a: usize, b: usize| if a == b { 1.0 } else { a as f32 / b.max(1) as f32 };
                        View { image, edge, scale: [ratio(image.w, w), ratio(image.h, h)], offset: [0.0; 2], data }
                    }
                }
            })
            .collect();
        let env = Env { code, views: &views, kernels: &kernels, limit: BATCH_STEPS };
        let mut start = Regs::new(code);
        code.consts.iter().for_each(|(r, v)| start.u[*r as usize] = *v);
        for (r, i) in &code.inputs {
            start.u[*r as usize] = self.input(*i, (w, h), scale, (0, 0));
        }
        run(&code.setup, &mut start, &env, 1).map_err(|e| self.too_long(code, e))?;
        let coord_y = code.inputs.iter().find(|i| i.1 == Input::CoordY).map(|i| i.0 as usize);
        let mut px = vec![[0.0f32; 4]; w * h];
        // The error of the first row that fails. Rows before it always run, so the result does
        // not depend on the number of threads.
        let first = AtomicUsize::new(usize::MAX);
        let failed: Mutex<Option<(usize, TooLong)>> = Mutex::new(None);
        let over = AtomicBool::new(false);
        px.par_chunks_mut(w.max(1)).enumerate().for_each_init(
            || {
                let mut r = Regs::new(code);
                r.u.copy_from_slice(&start.u);
                r
            },
            |regs, (y, row)| {
                let cancelled = self.inputs.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
                if cancelled || over.load(Ordering::Relaxed) || first.load(Ordering::Relaxed) < y {
                    return;
                }
                regs.steps = 0;
                if let Some(r) = coord_y {
                    regs.u[r] = (y as f32 + 0.5).to_bits();
                }
                let mut result = run(&code.row, regs, &env, 1);
                for (b, out) in row.chunks_mut(LANES).enumerate() {
                    if result.is_err() {
                        break;
                    }
                    let mut x = ZERO;
                    for (k, v) in x.0.iter_mut().enumerate() {
                        *v = ((b * LANES + k.min(out.len() - 1)) as f32 + 0.5).to_bits();
                    }
                    regs.v[0] = x;
                    result = run(&code.batch, regs, &env, out.len());
                    for (c, a) in code.outputs.iter().enumerate().take(4) {
                        if a.uniform {
                            let v = f32::from_bits(regs.u[a.reg as usize]);
                            out.iter_mut().for_each(|p| p[c] = v);
                        } else {
                            out.iter_mut().zip(&regs.v[a.reg as usize].0).for_each(|(p, v)| p[c] = f32::from_bits(*v));
                        }
                    }
                }
                if let Err(e) = result {
                    first.fetch_min(y, Ordering::Relaxed);
                    if let Ok(mut f) = failed.lock() {
                        if f.is_none_or(|f| y < f.0) {
                            *f = Some((y, e));
                        }
                    }
                }
                if total.fetch_add(regs.steps, Ordering::Relaxed) + regs.steps > TOTAL_STEPS {
                    over.store(true, Ordering::Relaxed);
                }
            },
        );
        if self.inputs.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("The shader was cancelled.".into());
        }
        if let Some((_, e)) = failed.into_inner().ok().flatten() {
            return Err(self.too_long(code, e));
        }
        if over.load(Ordering::Relaxed) {
            return Err("The shader stopped, because it needs too many steps for this image.".into());
        }
        Ok(FloatImage::from_floats(w, h, px))
    }
}

/// Runs all passes. The result has the size of `src`.
pub fn render(shader: &Shader, src: &FloatImage, inputs: &Inputs) -> Result<FloatImage, String> {
    let n = shader.passes.len();
    if let Some(t) = shader.program.textures.get(inputs.textures.len()) {
        return Err(format!("The texture `{}` has no image.", t.name));
    }
    // An image is necessary until the last pass that reads it.
    let last = |p: usize| (0..n).filter(|i| shader.passes[*i].images.contains(&Image::Pass(p as u16))).max().unwrap_or(p);
    let live = (0..n).map(|i| (0..=i).filter(|p| last(*p) >= i).count()).max().unwrap_or(0);
    let bytes = (src.w * src.h).saturating_mul(16).saturating_mul(live + 1);
    if bytes > MAX_MEMORY {
        return Err(format!("The shader needs {} MB of memory for its passes, but the limit is {} MB.", bytes >> 20, MAX_MEMORY >> 20));
    }
    let mut r = Runner { shader, inputs, src, results: Vec::new() };
    let total = AtomicU64::new(0);
    for i in 0..n {
        let image = r.pass(i, &total)?;
        r.results.push(Some(image));
        for p in 0..i {
            if last(p) <= i {
                r.results[p] = None;
            }
        }
    }
    r.results.pop().flatten().ok_or_else(|| "The shader has no pass.".into())
}

/// Converts an image with 8 bits for each channel.
pub fn from_surface(s: &Surface) -> FloatImage {
    FloatImage::from_rgba8(s.w as usize, s.h as usize, &s.data)
}

pub fn to_surface(image: &FloatImage) -> Surface {
    let mut out = Surface::blank(image.w as u32, image.h as u32);
    out.data.par_chunks_mut(4 * 4096).zip(image.px.par_chunks(4096)).for_each(|(out, px)| {
        for (o, p) in out.as_chunks_mut::<4>().0.iter_mut().zip(px) {
            *o = p.map(|v| {
                let v = if v > 0.0 { v } else { 0.0 };
                let v = if v < 1.0 { v } else { 1.0 };
                // The addition moves the rounded number to the low bits.
                (v * 255.0 + 1.0e-5 + 8_388_608.0).to_bits() as u8
            });
        }
    });
    out
}
