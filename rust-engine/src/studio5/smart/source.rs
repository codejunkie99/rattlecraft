//! The sources of smart objects: embedded files, embedded documents and linked files.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use rayon::prelude::*;
use serde_json::json;

use super::hash::Key;
use super::nested::{self, Context};
use super::resample::SourceImage;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::SaveRequest;
use crate::studio5::deep::pixels::{Transfer, decode as to_linear, encode as to_encoded};
use crate::studio5::deep::{self, DeepBuffer};

/// The content of one or more smart objects. Layers with the same source id show the same
/// content, and a change of the content updates all of them.
#[derive(Clone)]
pub struct SmartSource {
    /// A name in the form of a UUID. PSD files use the same form.
    pub id: String,
    /// File name with its extension.
    pub name: String,
    /// File type: the extension in lower case, for example `rcraft`, `psd`, `png`.
    pub ext: String,
    pub data: SourceData,
    /// Size of the content in pixels.
    pub w: u32,
    pub h: u32,
    /// 1 for content without smart objects, 2 when the content has smart objects, and so on.
    pub levels: u32,
    /// The decoded content. The first command that needs the pixels sets it.
    pub image: Option<Arc<SourceImage>>,
    /// The engine cannot decode this file type. `image` comes from the pixels of the layer.
    pub from_preview: bool,
}

#[derive(Clone)]
pub enum SourceData {
    /// The bytes of a file in the project.
    File(Arc<Vec<u8>>),
    /// A document in memory. It becomes a project file when the document is saved.
    Document(LiveDocument),
    /// A file outside the project.
    Linked(Link),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkStatus {
    /// The file is the same as at the last update.
    #[default]
    Ok,
    /// The file changed after the last update. The object still shows the old content.
    Modified,
    /// The file does not exist or the session cannot read it. The object keeps its content.
    Missing,
}

impl LinkStatus {
    pub fn name(self) -> &'static str {
        match self {
            LinkStatus::Ok => "ok",
            LinkStatus::Modified => "modified",
            LinkStatus::Missing => "missing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub path: String,
    /// The path from the folder of the project file. It finds the file again after the
    /// complete folder moved.
    pub relative: Option<String>,
    /// Hash and size of the file at the last update.
    pub key: u64,
    pub len: u64,
    pub status: LinkStatus,
}

impl Link {
    /// Checks the path with the file limits and reads the file.
    pub fn open(io: &IoPolicy, path: &str, project: Option<&Path>) -> Result<(Link, Vec<u8>), String> {
        let full = absolute(&io.resolve_read(path)?);
        let bytes = io.read(&full)?;
        let text = full.to_str().ok_or("The path of a linked file must be valid Unicode text")?.to_string();
        let relative = relative_path(project, &full);
        let link = Link { path: text, relative, key: file_key(&bytes), len: bytes.len() as u64, status: LinkStatus::Ok };
        Ok((link, bytes))
    }

    /// The places where the file can be, in the order of the search.
    fn places(&self, project: Option<&Path>) -> Vec<PathBuf> {
        let mut out = vec![PathBuf::from(&self.path)];
        if let (Some(dir), Some(rel)) = (project.and_then(Path::parent), &self.relative) {
            out.push(dir.join(rel));
        }
        out
    }

    /// Reads the file again. Returns the path that exists and the bytes.
    pub fn read(&self, io: &IoPolicy, project: Option<&Path>) -> Result<(PathBuf, Vec<u8>), String> {
        let mut first = None;
        for p in self.places(project) {
            match io.read(&p) {
                Ok(b) => return Ok((p, b)),
                Err(e) => first = first.or(Some(e)),
            }
        }
        Err(first.unwrap_or_else(|| format!("Cannot read {}", self.path)))
    }

    /// Compares the file on disk with the last update.
    pub fn check(&mut self, io: &IoPolicy, project: Option<&Path>) -> LinkStatus {
        self.status = match self.read(io, project) {
            Err(_) => LinkStatus::Missing,
            Ok((_, b)) if b.len() as u64 == self.len && file_key(&b) == self.key => LinkStatus::Ok,
            Ok(_) => LinkStatus::Modified,
        };
        self.status
    }
}

/// Applies a transfer curve to the colors.
fn with_curve(mut b: DeepBuffer, f: fn(f32) -> f32) -> DeepBuffer {
    Arc::make_mut(&mut b.rgba).par_chunks_mut(1 << 14).for_each(|part| {
        for p in part.chunks_exact_mut(4) {
            p[..3].iter_mut().for_each(|v| *v = f(*v));
        }
    });
    b
}

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The path of a file from the folder of the project. It has the separator `/` on each system, so the folder of a project can
/// move from Windows to macOS or Linux.
fn relative_path(project: Option<&Path>, file: &Path) -> Option<String> {
    let (project, file) = (absolute(project?), absolute(file));
    let parts: Option<Vec<&str>> = file.strip_prefix(project.parent()?).ok()?.components().map(|c| c.as_os_str().to_str()).collect();
    Some(parts?.join("/"))
}

pub fn file_key(bytes: &[u8]) -> u64 {
    Key::new(2).bytes(bytes).finish()
}

/// A document that stays open in memory. All copies of a smart object share it. It does not
/// change: an edit makes a new one.
#[derive(Clone)]
pub struct LiveDocument(Arc<Live>);

struct Live {
    session: Mutex<StudioSession>,
    encoded: OnceLock<Result<Encoded, String>>,
}

/// A document in the project file format.
#[derive(Clone)]
pub struct Encoded {
    pub bytes: Arc<Vec<u8>>,
    /// The file gives the same pixels as the document in memory.
    pub exact: bool,
}

impl LiveDocument {
    pub fn new(session: StudioSession) -> Self {
        Self(Arc::new(Live { session: Mutex::new(session), encoded: OnceLock::new() }))
    }

    fn lock(&self) -> MutexGuard<'_, StudioSession> {
        // The document does not change, so a panic in another thread leaves it valid.
        self.0.session.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn copy(&self) -> StudioSession {
        nested::copy_document(&self.lock())
    }

    /// Encodes the document for a file extension.
    pub fn encode(&self, ext: &str, quality: u8) -> Result<Vec<u8>, String> {
        // The encoder works in parallel, so it must not hold the lock.
        encode(&self.copy(), ext, quality)
    }

    /// The document as a project file. `image` has the key of its pixels. The first call does
    /// the work, and later calls return the same bytes.
    pub fn project_file(&self, image: Option<u64>) -> Result<Encoded, String> {
        let make = || {
            let s = self.copy();
            let bytes = encode(&s, "rcraft", 100)?;
            let ctx = Context { io: s.io.clone(), depth: s.v5.smart.depth.saturating_sub(1) };
            let exact = nested::open_bytes(&s.title, &bytes, &ctx).is_ok_and(|n| Some(SourceImage::new(nested::flatten(&n)).key) == image);
            Ok(Encoded { bytes: Arc::new(bytes), exact })
        };
        crate::studio5::once::once(&self.0.encoded, make).clone()
    }

    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Encodes a document with the save code of the engine.
pub fn encode(s: &StudioSession, ext: &str, quality: u8) -> Result<Vec<u8>, String> {
    let params = json!({ "quality": quality });
    s.encode_document(&SaveRequest { ext, quality, scale_pct: 100, params: &params })
}

/// The content of a source that is ready to use.
pub struct Content {
    pub data: SourceData,
    pub name: String,
    pub ext: String,
    pub image: Arc<SourceImage>,
    pub levels: u32,
}

impl Content {
    /// Decodes the bytes of a file.
    pub fn from_file(name: &str, bytes: Vec<u8>, ctx: &Context) -> Result<Content, String> {
        let (image, levels) = decode(name, &bytes, ctx)?;
        Ok(Content { ext: nested::file_type(name, &bytes), name: name.into(), data: SourceData::File(Arc::new(bytes)), image, levels })
    }

    /// Takes a document from memory. `ctx` belongs to the document around it.
    pub fn from_document(mut doc: StudioSession, name: String, ctx: &Context) -> Result<Content, String> {
        let levels = 1 + doc.v5.smart.levels();
        ctx.check_depth(levels)?;
        doc.title = name.clone();
        doc.v5.smart.depth = ctx.depth + 1;
        let image = Arc::new(SourceImage::new(nested::flatten(&doc)));
        Ok(Content { data: SourceData::Document(LiveDocument::new(doc)), name, ext: "rcraft".into(), image, levels })
    }
}

/// Decodes a file into its pixels and its levels of smart objects.
pub fn decode(name: &str, bytes: &[u8], ctx: &Context) -> Result<(Arc<SourceImage>, u32), String> {
    let n = nested::open_bytes(name, bytes, ctx)?;
    let levels = 1 + n.v5.smart.levels();
    ctx.check_depth(levels)?;
    Ok((Arc::new(SourceImage::new(nested::flatten(&n))), levels))
}

/// An error when the bytes are not a file that the engine opens.
pub fn check(name: &str, bytes: &[u8], ctx: &Context) -> Result<(), String> {
    decode(name, bytes, ctx).map(|_| ())
}

impl SmartSource {
    pub fn new(id: String, content: Content) -> Self {
        let mut s = Self {
            id,
            name: String::new(),
            ext: String::new(),
            data: SourceData::File(Arc::default()),
            w: 0,
            h: 0,
            levels: 1,
            image: None,
            from_preview: false,
        };
        s.set(content);
        s
    }

    /// Replaces the content and keeps the id.
    pub fn set(&mut self, c: Content) {
        (self.w, self.h) = (c.image.w(), c.image.h());
        self.data = c.data;
        self.name = c.name;
        self.ext = c.ext;
        self.levels = c.levels;
        self.image = Some(c.image);
        self.from_preview = false;
    }

    pub fn link(&self) -> Option<&Link> {
        match &self.data {
            SourceData::Linked(l) => Some(l),
            _ => None,
        }
    }

    /// The bytes of the content as a file. For a linked source this function reads the file.
    pub fn file_bytes(&self, io: &IoPolicy, project: Option<&Path>) -> Result<Arc<Vec<u8>>, String> {
        match &self.data {
            SourceData::File(b) => Ok(b.clone()),
            SourceData::Document(d) => Ok(d.project_file(self.image.as_ref().map(|i| i.key))?.bytes),
            SourceData::Linked(l) => Ok(Arc::new(l.read(io, project)?.1)),
        }
    }

    /// Opens the content as a separate document.
    pub fn open(&self, ctx: &Context, project: Option<&Path>) -> Result<StudioSession, String> {
        ctx.check_depth(1)?;
        let mut n = match &self.data {
            SourceData::File(b) => nested::open_bytes(&self.name, b, ctx)?,
            SourceData::Document(d) => {
                let mut n = d.copy();
                n.io = ctx.io.clone();
                n.v5.smart.depth = ctx.depth + 1;
                n
            }
            SourceData::Linked(l) => {
                let (path, bytes) = l.read(&ctx.io, project)?;
                let mut n = nested::open_bytes(&self.name, &bytes, ctx)?;
                n.path = Some(path);
                n
            }
        };
        n.title = self.name.clone();
        n.dirty = false;
        Ok(n)
    }

    /// A number for the content. It changes also when the 8-bit pixels stay the same.
    pub fn revision(&self) -> u64 {
        match &self.data {
            SourceData::File(b) => file_key(b),
            SourceData::Document(d) => Arc::as_ptr(&d.0) as usize as u64,
            SourceData::Linked(l) => l.key,
        }
    }

    /// The content as float pixels for a document with this depth. `img` is the 8-bit image of
    /// the content. It replaces content that the engine cannot decode with more precision.
    /// Nothing keeps the float pixels, so the caller frees them.
    pub fn float_pixels(&self, img: &SourceImage, ctx: &Context, project: Option<&Path>, depth: BitDepth) -> DeepBuffer {
        let to = Transfer::of(depth);
        let fine = if self.from_preview || img.only_8_bits.get() == Some(&true) { None } else { self.flat(ctx, project) };
        match fine {
            Some((from, b)) if from != BitDepth::U8 && (b.w, b.h) == (img.w(), img.h()) => {
                let from = Transfer::of(from);
                if from == to { b } else { with_curve(b, if to == Transfer::Linear { to_linear } else { to_encoded }) }
            }
            other => {
                if other.is_some_and(|o| o.0 == BitDepth::U8) {
                    // The next drawing does not decode the content again.
                    img.only_8_bits.get_or_init(|| true);
                }
                DeepBuffer::from_surface_as(&img.surface, to)
            }
        }
    }

    /// The depth and the float pixels of the content.
    fn flat(&self, ctx: &Context, project: Option<&Path>) -> Option<(BitDepth, DeepBuffer)> {
        let read = |s: &StudioSession| Some((deep::depth_of(s), deep::flat_pixels(s).ok()?));
        match &self.data {
            // The compositor works in parallel, so it must not hold the lock.
            SourceData::Document(d) => read(&d.copy()),
            SourceData::File(_) => read(&self.open(ctx, project).ok()?),
            SourceData::Linked(l) => {
                // A file that changed after the last update must not change the object.
                let bytes = l.read(&ctx.io, project).ok()?.1;
                if file_key(&bytes) != l.key {
                    return None;
                }
                read(&nested::open_bytes(&self.name, &bytes, ctx).ok()?)
            }
        }
    }

    /// Decodes the pixels when this did not happen before.
    pub fn load(&mut self, ctx: &Context, project: Option<&Path>) -> Result<Arc<SourceImage>, String> {
        if let Some(i) = &self.image {
            return Ok(i.clone());
        }
        let (image, levels) = match &self.data {
            SourceData::File(b) => decode(&self.name, b, ctx)?,
            SourceData::Document(d) => {
                let n = d.copy();
                (Arc::new(SourceImage::new(nested::flatten(&n))), self.levels)
            }
            SourceData::Linked(l) => decode(&self.name, &l.read(&ctx.io, project)?.1, ctx)?,
        };
        (self.w, self.h, self.levels) = (image.w(), image.h(), levels);
        self.image = Some(image.clone());
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    #[test]
    fn many_jobs_read_the_float_pixels_of_one_document() {
        // A worker that waits for the compositor takes other jobs. The document must thus have no lock in this time.
        let mut doc = StudioSession::new_blank("inner", 300, 300, Rgba8::new(10, 120, 230, 255));
        doc.bit_depth = BitDepth::F32;
        let ctx = Context::of(&doc);
        let source = SmartSource::new("id".into(), Content::from_document(doc, "inner.rcraft".into(), &ctx).unwrap());
        let want = source.flat(&ctx, None).unwrap().1;
        assert!((want.rgba[1] - to_linear(120.0 / 255.0)).abs() < 1e-5);
        (0..64).into_par_iter().with_max_len(1).for_each(|_| {
            let (depth, b) = source.flat(&ctx, None).unwrap();
            assert!(depth == BitDepth::F32 && (b.w, b.h) == (300, 300) && b.rgba == want.rgba);
        });
    }

    #[test]
    fn a_relative_path_exists_only_below_the_project_folder() {
        let p = Path::new("/work/job/poster.rcraft");
        let file = Path::new("/work/job").join("links").join("a.png");
        assert_eq!(relative_path(Some(p), &file).as_deref(), Some("links/a.png"), "the same text on each system");
        assert_eq!(relative_path(Some(p), Path::new("/work/other/a.png")), None);
        assert_eq!(relative_path(None, Path::new("/work/job/a.png")), None);
    }

    #[test]
    fn a_link_uses_the_relative_path_after_a_move() {
        let l = Link { path: "/old/links/a.png".into(), relative: Some("links/a.png".into()), key: 0, len: 0, status: LinkStatus::Ok };
        assert_eq!(l.places(None), [PathBuf::from("/old/links/a.png")]);
        assert_eq!(l.places(Some(Path::new("/new/p.rcraft"))), [PathBuf::from("/old/links/a.png"), PathBuf::from("/new/links/a.png")]);
    }
}
