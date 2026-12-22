//! RattleCraft Studio Pro v4 Engine — Ambitious Complete Suite (pure safe Rust, `#![forbid(unsafe_code)]`, zero extra deps):
//! - Video / GIF Animation Timeline (keyframes, per-frame layer visibility, live playback, real animated GIF89a export)
//! - 3D Scene / Mesh Viewer & Textured Software Rasterizer (Sphere, Cube, Torus, Cylinder, Plane; Z-buffer + Phong + UV map + wireframe)
//! - Local On-Device AI / Computational Studio (Generative Outpaint Expand, Auto Subject Mask, 2× Edge-Directed Super-Res, Bilateral Denoise)
//! - Safe Sandboxed Pixel Shader / Kernel Plugin VM (no `dlopen` / zero `unsafe`; live programmable `r,g,b,a,x,y,w,h` expression AST)
//! - Local Print Queue / IPP-Ready PDF Spooler (job tracking, copies, status, spool-to-disk, optional safe `lp` submission)
//! - Stylus Pressure / Tilt Simulation Curve (velocity-sensitive dynamic brush radius & opacity)

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame, RgbaImage};

use crate::formats_pro::{PrintSettings, export_print_pdf};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Document;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};

#[inline]
fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

#[inline]
fn sample_bilinear(src: &Surface, ux: f32, uy: f32) -> Rgba8 {
    let w = src.w.max(1);
    let h = src.h.max(1);
    let cx = ux.clamp(0.0, (w - 1) as f32);
    let cy = uy.clamp(0.0, (h - 1) as f32);
    let x0 = cx.floor() as u32;
    let y0 = cy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;
    let p00 = src.get_pixel(x0, y0);
    let p10 = src.get_pixel(x1, y0);
    let p01 = src.get_pixel(x0, y1);
    let p11 = src.get_pixel(x1, y1);
    let b = |a: u8, c: u8, d: u8, e: u8| -> u8 {
        let top = a as f32 * (1.0 - fx) + c as f32 * fx;
        let bot = d as f32 * (1.0 - fx) + e as f32 * fx;
        (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8
    };
    Rgba8::new(b(p00.r, p10.r, p01.r, p11.r), b(p00.g, p10.g, p01.g, p11.g), b(p00.b, p10.b, p01.b, p11.b), b(p00.a, p10.a, p01.a, p11.a))
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

// ============================================================================
// 1. Video / GIF Animation Timeline + Real Animated GIF89a Encoder
// ============================================================================

#[derive(Clone, Debug)]
pub struct TimelineFrame {
    pub name: String,
    pub duration_ms: u32,
    pub layer_vis: Vec<bool>,
    pub offset_y: i32,
    pub opacity_pct: u8,
}

#[derive(Clone, Debug)]
pub struct TimelineState {
    pub frames: Vec<TimelineFrame>,
    pub active_frame: usize,
    pub playing: bool,
    pub loop_forever: bool,
    pub out_path: String,
}

impl TimelineState {
    pub fn from_doc(doc: &Document) -> Self {
        let base_vis: Vec<bool> = doc.layers.iter().map(|l| l.flags.visible).collect();
        let mut f2_vis = base_vis.clone();
        if f2_vis.len() >= 3 {
            // Subtle twinkle/pulse animation out of the box
            let top = f2_vis.len() - 1;
            f2_vis[top] = !f2_vis[top];
        }
        Self {
            frames: vec![
                TimelineFrame { name: "Frame 1".into(), duration_ms: 180, layer_vis: base_vis.clone(), offset_y: 0, opacity_pct: 100 },
                TimelineFrame { name: "Frame 2".into(), duration_ms: 180, layer_vis: f2_vis, offset_y: -4, opacity_pct: 95 },
                TimelineFrame { name: "Frame 3".into(), duration_ms: 220, layer_vis: base_vis, offset_y: -8, opacity_pct: 100 },
            ],
            active_frame: 0,
            playing: false,
            loop_forever: true,
            out_path: crate::studio5::clock::output_dir().join("rattlecraft_anim.gif").display().to_string(),
        }
    }

    pub fn add_frame(&mut self, doc: &Document) {
        let vis: Vec<bool> = doc.layers.iter().map(|l| l.flags.visible).collect();
        let n = self.frames.len() + 1;
        self.frames.push(TimelineFrame { name: format!("Frame {n}"), duration_ms: 160, layer_vis: vis, offset_y: 0, opacity_pct: 100 });
        self.active_frame = self.frames.len().saturating_sub(1);
    }

    pub fn dup_frame(&mut self) {
        if let Some(f) = self.frames.get(self.active_frame).cloned() {
            let n = self.frames.len() + 1;
            self.frames.insert(self.active_frame + 1, TimelineFrame { name: format!("Frame {n}"), ..f });
            self.active_frame += 1;
        }
    }

    pub fn delete_frame(&mut self) {
        if self.frames.len() > 1 {
            self.frames.remove(self.active_frame);
            self.active_frame = self.active_frame.min(self.frames.len() - 1);
        }
    }

    pub fn step_next(&mut self) {
        if !self.frames.is_empty() {
            self.active_frame = (self.active_frame + 1) % self.frames.len();
        }
    }
}

/// Renders all Timeline frames into a real looping animated GIF89a byte stream. The frames have
/// only the data of the document. Use [`export_animated_gif_session`] if there is a session.
pub fn export_animated_gif(doc: &Document, tl: &TimelineState, max_w: u32) -> Result<Vec<u8>, String> {
    let blank = crate::session::StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    export_animated_gif_session(&blank, doc, tl, max_w)
}

/// The same as [`export_animated_gif`], with the styles, fills and masks of the session.
pub fn export_animated_gif_session(
    session: &crate::session::StudioSession,
    doc: &Document,
    tl: &TimelineState,
    max_w: u32,
) -> Result<Vec<u8>, String> {
    if tl.frames.is_empty() {
        return Err("Timeline has no frames".into());
    }
    let scale = if doc.w > max_w && max_w > 0 { max_w as f32 / doc.w as f32 } else { 1.0 };
    let tw = ((doc.w as f32 * scale).round() as u32).max(16);
    let th = ((doc.h as f32 * scale).round() as u32).max(16);

    let mut out = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut out);
        if tl.loop_forever {
            enc.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
        }
        for fr in &tl.frames {
            let mut d = doc.clone_doc();
            let n_layers = d.layers.len();
            for (i, l) in d.layers.iter_mut().enumerate() {
                if let Some(&vis) = fr.layer_vis.get(i) {
                    l.flags.visible = vis;
                }
                if i + 1 == n_layers || l.kind == crate::rt_core::doc::LayerKind::Text {
                    l.offset_y += fr.offset_y;
                }
            }
            let flat = crate::studio5::compositor::composite_doc(session, &d);
            let scaled = if (scale - 1.0).abs() > 0.01 {
                crate::studio5::transform::resample::resize_surface(&flat, tw, th, &Default::default())?
            } else {
                flat
            };
            let mut img = RgbaImage::new(scaled.w, scaled.h);
            for y in 0..scaled.h {
                for x in 0..scaled.w {
                    let p = scaled.get_pixel(x, y);
                    let a = ((p.a as u32 * fr.opacity_pct as u32) / 100) as u8;
                    img.put_pixel(x, y, image::Rgba([p.r, p.g, p.b, a]));
                }
            }
            let delay = Delay::from_numer_denom_ms(fr.duration_ms.max(20), 1);
            enc.encode_frame(Frame::from_parts(img, 0, 0, delay)).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

// ============================================================================
// 2. 3D Scene / Mesh Viewer & Textured Software Rasterizer (Z-Buffer + Phong)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshKind {
    Sphere,
    Cube,
    Torus,
    Cylinder,
    Plane,
}

impl MeshKind {
    pub fn label(self) -> &'static str {
        match self {
            MeshKind::Sphere => "Sphere",
            MeshKind::Cube => "Cube",
            MeshKind::Torus => "Torus",
            MeshKind::Cylinder => "Cylinder",
            MeshKind::Plane => "Plane",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Scene3DState {
    pub mesh: MeshKind,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub zoom: f32,
    pub light_az_deg: f32,
    pub specular: f32,
    pub wireframe: bool,
}

impl Default for Scene3DState {
    fn default() -> Self {
        Self { mesh: MeshKind::Sphere, yaw_deg: 28.0, pitch_deg: 18.0, zoom: 1.0, light_az_deg: 42.0, specular: 0.65, wireframe: false }
    }
}

#[derive(Clone, Copy)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}
impl V3 {
    fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn norm(self) -> V3 {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z).sqrt().max(1e-6);
        V3::new(self.x / l, self.y / l, self.z / l)
    }
}

#[derive(Clone, Copy)]
struct Vertex {
    p: V3,
    n: V3,
    u: f32,
    v: f32,
}

fn build_mesh(kind: MeshKind) -> (Vec<Vertex>, Vec<[usize; 3]>) {
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    match kind {
        MeshKind::Plane => {
            let n = V3::new(0.0, 0.0, 1.0);
            verts.push(Vertex { p: V3::new(-1.1, -0.7, 0.0), n, u: 0.0, v: 1.0 });
            verts.push(Vertex { p: V3::new(1.1, -0.7, 0.0), n, u: 1.0, v: 1.0 });
            verts.push(Vertex { p: V3::new(1.1, 0.7, 0.0), n, u: 1.0, v: 0.0 });
            verts.push(Vertex { p: V3::new(-1.1, 0.7, 0.0), n, u: 0.0, v: 0.0 });
            tris.push([0, 1, 2]);
            tris.push([0, 2, 3]);
        }
        MeshKind::Cube => {
            let faces: &[(V3, [V3; 4])] = &[
                (
                    V3::new(0.0, 0.0, 1.0),
                    [V3::new(-0.75, -0.75, 0.75), V3::new(0.75, -0.75, 0.75), V3::new(0.75, 0.75, 0.75), V3::new(-0.75, 0.75, 0.75)],
                ),
                (
                    V3::new(0.0, 0.0, -1.0),
                    [V3::new(0.75, -0.75, -0.75), V3::new(-0.75, -0.75, -0.75), V3::new(-0.75, 0.75, -0.75), V3::new(0.75, 0.75, -0.75)],
                ),
                (
                    V3::new(1.0, 0.0, 0.0),
                    [V3::new(0.75, -0.75, 0.75), V3::new(0.75, -0.75, -0.75), V3::new(0.75, 0.75, -0.75), V3::new(0.75, 0.75, 0.75)],
                ),
                (
                    V3::new(-1.0, 0.0, 0.0),
                    [V3::new(-0.75, -0.75, -0.75), V3::new(-0.75, -0.75, 0.75), V3::new(-0.75, 0.75, 0.75), V3::new(-0.75, 0.75, -0.75)],
                ),
                (
                    V3::new(0.0, 1.0, 0.0),
                    [V3::new(-0.75, 0.75, 0.75), V3::new(0.75, 0.75, 0.75), V3::new(0.75, 0.75, -0.75), V3::new(-0.75, 0.75, -0.75)],
                ),
                (
                    V3::new(0.0, -1.0, 0.0),
                    [V3::new(-0.75, -0.75, -0.75), V3::new(0.75, -0.75, -0.75), V3::new(0.75, -0.75, 0.75), V3::new(-0.75, -0.75, 0.75)],
                ),
            ];
            let uvs = [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)];
            for &(n, corners) in faces {
                let b = verts.len();
                for i in 0..4 {
                    verts.push(Vertex { p: corners[i], n, u: uvs[i].0, v: uvs[i].1 });
                }
                tris.push([b, b + 1, b + 2]);
                tris.push([b, b + 2, b + 3]);
            }
        }
        MeshKind::Sphere => {
            let stacks = 18usize;
            let slices = 28usize;
            for i in 0..=stacks {
                let v = i as f32 / stacks as f32;
                let phi = v * std::f32::consts::PI;
                for j in 0..=slices {
                    let u = j as f32 / slices as f32;
                    let theta = u * std::f32::consts::TAU;
                    let x = phi.sin() * theta.cos();
                    let y = phi.cos();
                    let z = phi.sin() * theta.sin();
                    let p = V3::new(x * 0.92, y * 0.92, z * 0.92);
                    verts.push(Vertex { p, n: V3::new(x, y, z).norm(), u, v });
                }
            }
            for i in 0..stacks {
                for j in 0..slices {
                    let a = i * (slices + 1) + j;
                    let b = a + slices + 1;
                    tris.push([a, b, a + 1]);
                    tris.push([a + 1, b, b + 1]);
                }
            }
        }
        MeshKind::Torus => {
            let rings = 24usize;
            let sides = 16usize;
            let r_maj = 0.72f32;
            let r_min = 0.28f32;
            for i in 0..=rings {
                let u = i as f32 / rings as f32;
                let th = u * std::f32::consts::TAU;
                for j in 0..=sides {
                    let v = j as f32 / sides as f32;
                    let ph = v * std::f32::consts::TAU;
                    let c = r_maj + r_min * ph.cos();
                    let p = V3::new(c * th.cos(), r_min * ph.sin(), c * th.sin());
                    let n = V3::new(ph.cos() * th.cos(), ph.sin(), ph.cos() * th.sin()).norm();
                    verts.push(Vertex { p, n, u, v });
                }
            }
            for i in 0..rings {
                for j in 0..sides {
                    let a = i * (sides + 1) + j;
                    let b = a + sides + 1;
                    tris.push([a, b, a + 1]);
                    tris.push([a + 1, b, b + 1]);
                }
            }
        }
        MeshKind::Cylinder => {
            let segs = 26usize;
            for i in 0..=1 {
                let y = if i == 0 { -0.82f32 } else { 0.82f32 };
                for j in 0..=segs {
                    let u = j as f32 / segs as f32;
                    let th = u * std::f32::consts::TAU;
                    let (sn, cs) = th.sin_cos();
                    verts.push(Vertex { p: V3::new(cs * 0.68, y, sn * 0.68), n: V3::new(cs, 0.0, sn), u, v: 1.0 - i as f32 });
                }
            }
            for j in 0..segs {
                let a = j;
                let b = j + segs + 1;
                tris.push([a, b, a + 1]);
                tris.push([a + 1, b, b + 1]);
            }
        }
    }
    (verts, tris)
}

fn rotate_v3(p: V3, yaw: f32, pitch: f32) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let x1 = p.x * cy + p.z * sy;
    let z1 = -p.x * sy + p.z * cy;
    let y2 = p.y * cp - z1 * sp;
    let z2 = p.y * sp + z1 * cp;
    V3::new(x1, y2, z2)
}

/// Renders a Z-buffered, Phong-lit, document-textured 3D mesh into a `Surface`.
pub fn render_3d_scene(texture: &Surface, w: u32, h: u32, st: &Scene3DState) -> Surface {
    let mut out = Surface::new(w, h, Rgba8::new(18, 22, 32, 255));
    // Subtle studio gradient backdrop
    for y in 0..h {
        let t = y as f32 / h.max(1) as f32;
        let r = (22.0 * (1.0 - t) + 10.0 * t) as u8;
        let g = (27.0 * (1.0 - t) + 12.0 * t) as u8;
        let b = (40.0 * (1.0 - t) + 20.0 * t) as u8;
        for x in 0..w {
            out.set_pixel(x, y, Rgba8::new(r, g, b, 255));
        }
    }
    let mut zbuf = vec![f32::INFINITY; (w * h) as usize];
    let (verts, tris) = build_mesh(st.mesh);
    let yaw = st.yaw_deg.to_radians();
    let pitch = st.pitch_deg.to_radians();
    let (la_s, la_c) = st.light_az_deg.to_radians().sin_cos();
    let light_dir = V3::new(la_s * 0.8, 0.55, la_c * 0.8).norm();
    let fov = (h as f32 * 0.78) * st.zoom.clamp(0.4, 2.5);
    let cam_z = 3.2f32;

    let xform = |v: Vertex| -> (V3, V3, f32, f32, f32, f32) {
        let rp = rotate_v3(v.p, yaw, pitch);
        let rn = rotate_v3(v.n, yaw, pitch).norm();
        let pz = (cam_z - rp.z).max(0.2);
        let sx = w as f32 * 0.5 + (rp.x / pz) * fov;
        let sy = h as f32 * 0.5 - (rp.y / pz) * fov;
        (V3::new(sx, sy, pz), rn, v.u, v.v, pz, 1.0)
    };

    let edge = |a: V3, b: V3, c: V3| (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x);
    for tri in tris {
        let (a, na, ua, va, _, _) = xform(verts[tri[0]]);
        let (b, nb, ub, vb, _, _) = xform(verts[tri[1]]);
        let (c, nc, uc, vc, _, _) = xform(verts[tri[2]]);
        let area = edge(a, b, c);
        if area.abs() < 0.001 {
            continue;
        }
        if st.wireframe {
            for (p0, p1) in [(a, b), (b, c), (c, a)] {
                let steps = ((p1.x - p0.x).hypot(p1.y - p0.y).ceil() as i32).clamp(1, 300);
                for k in 0..=steps {
                    let f = k as f32 / steps as f32;
                    let ix = (p0.x + (p1.x - p0.x) * f).round() as i32;
                    let iy = (p0.y + (p1.y - p0.y) * f).round() as i32;
                    if ix >= 0 && iy >= 0 && (ix as u32) < w && (iy as u32) < h {
                        out.set_pixel(ix as u32, iy as u32, Rgba8::new(56, 189, 248, 255));
                    }
                }
            }
            continue;
        }
        let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as i32;
        let max_x = a.x.max(b.x).max(c.x).ceil().min((w - 1) as f32) as i32;
        let min_y = a.y.min(b.y).min(c.y).floor().max(0.0) as i32;
        let max_y = a.y.max(b.y).max(c.y).ceil().min((h - 1) as f32) as i32;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let pt = V3::new(px as f32 + 0.5, py as f32 + 0.5, 0.0);
                let w0 = edge(b, c, pt) / area;
                let w1 = edge(c, a, pt) / area;
                let w2 = edge(a, b, pt) / area;
                if w0 < -0.002 || w1 < -0.002 || w2 < -0.002 {
                    continue;
                }
                let z = w0 * a.z + w1 * b.z + w2 * c.z;
                let idx = (py as u32 * w + px as u32) as usize;
                if z >= zbuf[idx] {
                    continue;
                }
                zbuf[idx] = z;
                let n = V3::new(w0 * na.x + w1 * nb.x + w2 * nc.x, w0 * na.y + w1 * nb.y + w2 * nc.y, w0 * na.z + w1 * nb.z + w2 * nc.z).norm();
                let u = (w0 * ua + w1 * ub + w2 * uc).rem_euclid(1.0);
                let v = (w0 * va + w1 * vb + w2 * vc).rem_euclid(1.0);
                let tex = sample_bilinear(texture, u * (texture.w - 1) as f32, v * (texture.h - 1) as f32);
                let diff = n.dot(light_dir).abs().max(0.0);
                let half_v = V3::new(light_dir.x, light_dir.y, light_dir.z + 1.0).norm();
                let spec = n.dot(half_v).abs().powf(24.0) * st.specular;
                let shade = 0.24 + 0.78 * diff;
                let r = clamp_u8((tex.r as f32 * shade + spec * 255.0).round() as i32);
                let g = clamp_u8((tex.g as f32 * shade + spec * 255.0).round() as i32);
                let bl = clamp_u8((tex.b as f32 * shade + spec * 255.0).round() as i32);
                out.set_pixel(px as u32, py as u32, Rgba8::new(r, g, bl, 255));
            }
        }
    }
    out
}

// ============================================================================
// 3. Local On-Device AI / Computational Studio (No Cloud Keys / Honest Scope)
// ============================================================================

/// Outpaints the canvas outward by `pad_pct` on all 4 sides using mirrored boundary texture + grain synthesis.
pub fn ai_generative_expand(src: &Surface, pad_pct: u8) -> Surface {
    let pct = pad_pct.clamp(5, 50) as f32 / 100.0;
    // The margins become smaller at the largest document size. The picture itself keeps its size.
    let margin = |side: u32| ((side as f32 * pct).round() as u32).max(8).min(MAX_DIM.saturating_sub(side) / 2);
    let (pw, ph) = (margin(src.w), margin(src.h));
    let (nw, nh) = (src.w + pw * 2, src.h + ph * 2);
    let mut out = Surface::new(nw, nh, Rgba8::transparent());
    for y in 0..nh {
        let sy = if y < ph {
            ph - 1 - y
        } else if y >= ph + src.h {
            src.h.saturating_sub(1).saturating_sub(y - (ph + src.h))
        } else {
            y - ph
        }
        .min(src.h - 1);
        for x in 0..nw {
            let sx = if x < pw {
                pw - 1 - x
            } else if x >= pw + src.w {
                src.w.saturating_sub(1).saturating_sub(x - (pw + src.w))
            } else {
                x - pw
            }
            .min(src.w - 1);
            let inside = x >= pw && x < pw + src.w && y >= ph && y < ph + src.h;
            let mut p = src.get_pixel(sx, sy);
            if !inside {
                // Soft blend + subtle grain synthesis to avoid obvious hard reflection seam
                let dist = (if x < pw {
                    pw - x
                } else if x >= pw + src.w {
                    x - (pw + src.w - 1)
                } else {
                    0
                })
                .max(if y < ph {
                    ph - y
                } else if y >= ph + src.h {
                    y - (ph + src.h - 1)
                } else {
                    0
                }) as f32;
                let fall = (dist / pw.max(ph) as f32).clamp(0.0, 1.0);
                let n = ((hash_u32(x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)) & 255) as f32 - 127.5) * 0.06 * fall;
                let fade = 1.0 - fall * 0.14;
                p = Rgba8::new(
                    clamp_u8((p.r as f32 * fade + n * 20.0).round() as i32),
                    clamp_u8((p.g as f32 * fade + n * 20.0).round() as i32),
                    clamp_u8((p.b as f32 * fade + n * 20.0).round() as i32),
                    p.a,
                );
            }
            out.set_pixel(x, y, p);
        }
    }
    out
}

/// Auto Subject Selection via border background-model distance + central saliency prior.
pub fn ai_auto_subject_mask(src: &Surface) -> Mask8 {
    let w = src.w;
    let h = src.h;
    let mut br = 0.0f32;
    let mut bg = 0.0f32;
    let mut bb = 0.0f32;
    let mut cnt = 0.0f32;
    for x in 0..w {
        let p0 = src.get_pixel(x, 0);
        let p1 = src.get_pixel(x, h.saturating_sub(1));
        br += p0.r as f32 + p1.r as f32;
        bg += p0.g as f32 + p1.g as f32;
        bb += p0.b as f32 + p1.b as f32;
        cnt += 2.0;
    }
    for y in 0..h {
        let p0 = src.get_pixel(0, y);
        let p1 = src.get_pixel(w.saturating_sub(1), y);
        br += p0.r as f32 + p1.r as f32;
        bg += p0.g as f32 + p1.g as f32;
        bb += p0.b as f32 + p1.b as f32;
        cnt += 2.0;
    }
    br /= cnt.max(1.0);
    bg /= cnt.max(1.0);
    bb /= cnt.max(1.0);
    let mut m = Mask8::new(w, h, 0);
    for y in 0..h {
        let ny = (y as f32 / h.max(1) as f32) - 0.5;
        for x in 0..w {
            let nx = (x as f32 / w.max(1) as f32) - 0.5;
            let p = src.get_pixel(x, y);
            let cd = ((p.r as f32 - br).powi(2) + (p.g as f32 - bg).powi(2) + (p.b as f32 - bb).powi(2)).sqrt() / 220.0;
            let sal = (1.0 - (nx * nx + ny * ny).sqrt() * 1.45).clamp(0.0, 1.0);
            let score = (cd * 0.72 + sal * 0.42 - 0.24).clamp(0.0, 1.0);
            m.set(x, y, clamp_u8((score * 255.0).round() as i32));
        }
    }
    m
}

/// 2× Edge-Directed Super-Resolution Upscale (high-quality resize + edge-aware unsharp refinement).
pub fn ai_super_res_2x(src: &Surface) -> Surface {
    // Both sides use the same factor, also at the largest document size.
    let factor = (MAX_DIM as f64 / src.w.max(src.h).max(1) as f64).min(2.0);
    let side = |v: u32| ((v as f64 * factor).round() as u32).max(1);
    let (nw, nh) = (side(src.w), side(src.h));
    let up = crate::studio5::transform::resample::resize_surface(src, nw, nh, &Default::default()).unwrap_or_else(|_| src.resample_bilinear(nw, nh));
    let mut out = up.clone_surface();
    if nw >= 3 && nh >= 3 {
        for y in 1..(nh - 1) {
            for x in 1..(nw - 1) {
                let c = up.get_pixel(x, y);
                let l = up.get_pixel(x - 1, y);
                let r = up.get_pixel(x + 1, y);
                let u = up.get_pixel(x, y - 1);
                let d = up.get_pixel(x, y + 1);
                let lap_r = c.r as f32 * 4.0 - (l.r as f32 + r.r as f32 + u.r as f32 + d.r as f32);
                let lap_g = c.g as f32 * 4.0 - (l.g as f32 + r.g as f32 + u.g as f32 + d.g as f32);
                let lap_b = c.b as f32 * 4.0 - (l.b as f32 + r.b as f32 + u.b as f32 + d.b as f32);
                out.set_pixel(
                    x,
                    y,
                    Rgba8::new(
                        clamp_u8((c.r as f32 + lap_r * 0.42).round() as i32),
                        clamp_u8((c.g as f32 + lap_g * 0.42).round() as i32),
                        clamp_u8((c.b as f32 + lap_b * 0.42).round() as i32),
                        c.a,
                    ),
                );
            }
        }
    }
    out
}

/// Edge-preserving bilateral denoise filter.
pub fn ai_denoise_bilateral(src: &Surface, strength: u8) -> Surface {
    let sigma_c = (strength.clamp(5, 100) as f32) * 0.9;
    let inv_c = -1.0 / (2.0 * sigma_c * sigma_c);
    let mut out = src.clone_surface();
    let w = src.w as i32;
    let h = src.h as i32;
    for y in 0..h {
        for x in 0..w {
            let c = src.get_pixel(x as u32, y as u32);
            let (mut sr, mut sg, mut sb, mut ws) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for dy in -2..=2 {
                let py = (y + dy).clamp(0, h - 1) as u32;
                for dx in -2..=2 {
                    let px = (x + dx).clamp(0, w - 1) as u32;
                    let q = src.get_pixel(px, py);
                    let cd2 = (q.r as f32 - c.r as f32).powi(2) + (q.g as f32 - c.g as f32).powi(2) + (q.b as f32 - c.b as f32).powi(2);
                    let wt = (cd2 * inv_c).exp() * (-(dx * dx + dy * dy) as f32 / 8.0).exp();
                    sr += q.r as f32 * wt;
                    sg += q.g as f32 * wt;
                    sb += q.b as f32 * wt;
                    ws += wt;
                }
            }
            out.set_pixel(x as u32, y as u32, Rgba8::new(clamp_u8((sr / ws) as i32), clamp_u8((sg / ws) as i32), clamp_u8((sb / ws) as i32), c.a));
        }
    }
    out
}

// ============================================================================
// 4. Safe Sandboxed Pixel Shader / Kernel Plugin VM (Zero `unsafe` / Zero `dlopen`)
// ============================================================================

#[derive(Clone, Debug)]
pub struct ShaderPluginPreset {
    pub name: &'static str,
    pub code: &'static str,
}

pub fn shader_plugin_presets() -> &'static [ShaderPluginPreset] {
    &[
        ShaderPluginPreset { name: "Solar Flare", code: "r = clamp(r * 1.28 + 0.06, 0, 1); g = clamp(g * 0.96, 0, 1); b = clamp(b * 0.72, 0, 1)" },
        ShaderPluginPreset {
            name: "Scanline CRT",
            code: "scan = 0.78 + 0.22 * sin(y * 180); r = r * scan * 1.06; g = g * scan; b = b * scan * 1.12",
        },
        ShaderPluginPreset { name: "Radial Prism", code: "d = sin(x * 18 + y * 12) * 0.14; r = clamp(r + d, 0, 1); b = clamp(b - d, 0, 1)" },
        ShaderPluginPreset { name: "Cyber Invert", code: "r = 1 - r; g = clamp(g * 1.15, 0, 1); b = 1 - b * 0.7" },
        ShaderPluginPreset { name: "Noir Silver", code: "r = clamp(luma * 1.25 - 0.1, 0, 1); g = r; b = r" },
    ]
}

#[derive(Clone, Debug)]
enum Tok {
    Num(f32),
    Ident(String),
    Op(char),
    LP,
    RP,
    Comma,
}

fn tokenize_expr(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() || ch == '.' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if let Ok(n) = s[start..i].parse::<f32>() {
                out.push(Tok::Num(n));
            }
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(s[start..i].to_ascii_lowercase()));
        } else if "+-*/".contains(ch) {
            out.push(Tok::Op(ch));
            i += 1;
        } else if ch == '(' {
            out.push(Tok::LP);
            i += 1;
        } else if ch == ')' {
            out.push(Tok::RP);
            i += 1;
        } else if ch == ',' {
            out.push(Tok::Comma);
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug)]
enum Expr {
    Num(f32),
    Var(String),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}
impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn parse_add(&mut self) -> Expr {
        let mut lhs = self.parse_mul();
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.pos += 1;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(self.parse_mul()));
        }
        lhs
    }
    fn parse_mul(&mut self) -> Expr {
        let mut lhs = self.parse_atom();
        while let Some(Tok::Op(op @ ('*' | '/'))) = self.peek().cloned() {
            self.pos += 1;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(self.parse_atom()));
        }
        lhs
    }
    fn parse_atom(&mut self) -> Expr {
        match self.peek().cloned() {
            Some(Tok::Op('-')) => {
                self.pos += 1;
                Expr::Bin('-', Box::new(Expr::Num(0.0)), Box::new(self.parse_atom()))
            }
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Expr::Num(n)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                if matches!(self.peek(), Some(Tok::LP)) {
                    self.pos += 1;
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Tok::RP)) {
                        loop {
                            args.push(self.parse_add());
                            if matches!(self.peek(), Some(Tok::Comma)) {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    if matches!(self.peek(), Some(Tok::RP)) {
                        self.pos += 1;
                    }
                    Expr::Call(name, args)
                } else {
                    Expr::Var(name)
                }
            }
            Some(Tok::LP) => {
                self.pos += 1;
                let e = self.parse_add();
                if matches!(self.peek(), Some(Tok::RP)) {
                    self.pos += 1;
                }
                e
            }
            _ => Expr::Num(0.0),
        }
    }
}

fn eval_expr(e: &Expr, vars: &mut [(String, f32)]) -> f32 {
    match e {
        Expr::Num(n) => *n,
        Expr::Var(k) => vars.iter().find(|(n, _)| n == k).map_or(0.0, |(_, v)| *v),
        Expr::Bin(op, a, b) => {
            let av = eval_expr(a, vars);
            let bv = eval_expr(b, vars);
            match op {
                '+' => av + bv,
                '-' => av - bv,
                '*' => av * bv,
                '/' => {
                    if bv.abs() < 1e-6 {
                        0.0
                    } else {
                        av / bv
                    }
                }
                _ => av,
            }
        }
        Expr::Call(fn_name, args) => {
            let mut vals = args.iter().map(|a| eval_expr(a, vars)).collect::<Vec<_>>();
            let get = |vs: &mut [f32], i: usize| vs.get(i).copied().unwrap_or(0.0);
            match fn_name.as_str() {
                "sin" => get(&mut vals, 0).sin(),
                "cos" => get(&mut vals, 0).cos(),
                "abs" => get(&mut vals, 0).abs(),
                "sqrt" => get(&mut vals, 0).max(0.0).sqrt(),
                "min" => get(&mut vals, 0).min(get(&mut vals, 1)),
                "max" => get(&mut vals, 0).max(get(&mut vals, 1)),
                "clamp" => get(&mut vals, 0).clamp(get(&mut vals, 1), get(&mut vals, 2)),
                "pow" => get(&mut vals, 0).max(0.0).powf(get(&mut vals, 1)),
                _ => 0.0,
            }
        }
    }
}

/// Evaluates a safe sandboxed semicolon-separated pixel shader script across `src`.
pub fn run_shader_vm(src: &Surface, script: &str) -> Result<Surface, String> {
    let mut stmts = Vec::new();
    for part in script.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            return Err(format!("Expected 'var = expr' in '{trimmed}'"));
        };
        let mut p = Parser { toks: tokenize_expr(rhs), pos: 0 };
        stmts.push((lhs.trim().to_ascii_lowercase(), p.parse_add()));
    }
    if stmts.is_empty() {
        return Err("Empty shader script".into());
    }
    let mut out = src.clone_surface();
    let wf = src.w.max(1) as f32;
    let hf = src.h.max(1) as f32;
    for y in 0..src.h {
        let ny = y as f32 / hf;
        for x in 0..src.w {
            let nx = x as f32 / wf;
            let p = src.get_pixel(x, y);
            let r0 = p.r as f32 / 255.0;
            let g0 = p.g as f32 / 255.0;
            let b0 = p.b as f32 / 255.0;
            let a0 = p.a as f32 / 255.0;
            let luma = 0.2126 * r0 + 0.7152 * g0 + 0.0722 * b0;
            let mut vars = vec![
                ("r".into(), r0),
                ("g".into(), g0),
                ("b".into(), b0),
                ("a".into(), a0),
                ("x".into(), nx),
                ("y".into(), ny),
                ("luma".into(), luma),
            ];
            for (lhs, expr) in &stmts {
                let v = eval_expr(expr, &mut vars);
                if let Some((_, slot)) = vars.iter_mut().find(|(n, _)| n == lhs) {
                    *slot = v;
                } else {
                    vars.push((lhs.clone(), v));
                }
            }
            let getv = |k: &str| vars.iter().find(|(n, _)| n == k).map_or(0.0, |(_, v)| *v);
            out.set_pixel(
                x,
                y,
                Rgba8::new(
                    clamp_u8((getv("r").clamp(0.0, 1.0) * 255.0).round() as i32),
                    clamp_u8((getv("g").clamp(0.0, 1.0) * 255.0).round() as i32),
                    clamp_u8((getv("b").clamp(0.0, 1.0) * 255.0).round() as i32),
                    clamp_u8((getv("a").clamp(0.0, 1.0) * 255.0).round() as i32),
                ),
            );
        }
    }
    Ok(out)
}

// ============================================================================
// 5. Local Print Queue / IPP-Ready PDF Spooler
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintJobStatus {
    Queued,
    Spooled,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct PrintJob {
    pub id: u64,
    pub doc_title: String,
    pub copies: u8,
    pub paper: String,
    pub spool_path: String,
    pub bytes: usize,
    pub status: PrintJobStatus,
}

#[derive(Clone, Debug, Default)]
pub struct PrintQueueState {
    pub jobs: Vec<PrintJob>,
    pub next_id: u64,
    pub copies: u8,
    pub spool_dir: String,
}

impl PrintQueueState {
    pub fn new() -> Self {
        Self { jobs: Vec::new(), next_id: 1, copies: 1, spool_dir: crate::studio5::clock::temp_dir().join("rattlecraft_spool").display().to_string() }
    }

    pub fn submit_pdf_job(
        &mut self,
        flat: &Surface,
        doc_title: &str,
        cfg: &PrintSettings,
        io: &crate::io_policy::IoPolicy,
    ) -> Result<PrintJob, String> {
        let ts = crate::studio5::clock::unix_seconds();
        let pdf = export_print_pdf(flat, cfg)?;
        let dir = if io.is_confined() { io.default_output("spool") } else { std::path::PathBuf::from(&self.spool_dir) };
        let id = self.next_id;
        let spool_path = io.write(dir.join(format!("job_{id}_{ts}.pdf")), &pdf)?.display().to_string();
        self.next_id += 1;
        let job = PrintJob {
            id,
            doc_title: doc_title.into(),
            copies: self.copies.clamp(1, 99),
            paper: cfg.paper_name.clone(),
            spool_path,
            bytes: pdf.len(),
            status: PrintJobStatus::Spooled,
        };
        self.jobs.push(job.clone());
        Ok(job)
    }

    pub fn cancel_job(&mut self, id: u64) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = PrintJobStatus::Cancelled;
        }
    }
}

// ============================================================================
// 6. Stylus Pressure / Tilt Velocity Dynamics Curve
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressureCurve {
    Off,
    Soft,
    Linear,
    Firm,
}

impl PressureCurve {
    pub fn label(self) -> &'static str {
        match self {
            PressureCurve::Off => "Pen: Off",
            PressureCurve::Soft => "Pen: Soft",
            PressureCurve::Linear => "Pen: Lin",
            PressureCurve::Firm => "Pen: Firm",
        }
    }

    pub fn next(self) -> Self {
        match self {
            PressureCurve::Off => PressureCurve::Soft,
            PressureCurve::Soft => PressureCurve::Linear,
            PressureCurve::Linear => PressureCurve::Firm,
            PressureCurve::Firm => PressureCurve::Off,
        }
    }

    /// Computes dynamic radius/opacity factor `[0.25..=1.0]` from drag segment speed (px/move).
    pub fn factor_from_velocity(self, dist_px: f32) -> f32 {
        if self == PressureCurve::Off {
            return 1.0;
        }
        let slow = (1.0 - (dist_px / 48.0)).clamp(0.0, 1.0);
        let mapped = match self {
            PressureCurve::Off => 1.0,
            PressureCurve::Soft => slow.powf(0.6),
            PressureCurve::Linear => slow,
            PressureCurve::Firm => slow.powf(1.8),
        };
        0.28 + 0.72 * mapped
    }
}
