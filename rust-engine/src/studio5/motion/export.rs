//! Export and import of animations, video files, picture sequences and sound.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use image::AnimationDecoder;
use rayon::prelude::*;
use serde_json::{Value, json};

use super::audio::{self, Format};
use super::codec::{anim, gif, png, video as files};
use super::h264;
use super::media::Media;
use super::model::*;
use super::render::{At, render_frames};
use super::state::State;
use super::time::{FrameRate, SECOND, Ticks, scale_round, to_seconds};
use super::transform::scaled_size;
use super::video::natural_rate;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// The frames of an export.
pub struct Plan {
    pub frames: Vec<(At, Ticks)>,
    pub size: (u32, u32),
    pub plays: u32,
    /// The start on the timeline, for the sound.
    pub from: Ticks,
    /// Set when all frames have the same duration.
    pub rate: Option<FrameRate>,
    job: Option<Arc<Job>>,
}

impl Plan {
    pub fn duration(&self) -> Ticks {
        self.frames.iter().map(|f| f.1).sum()
    }
}

/// The largest number of frames in one export.
const MAX_EXPORT: i64 = 200_000;

pub fn plan(session: &StudioSession, state: &State, p: Params, constant: bool) -> Result<Plan, String> {
    let fps = p.get("fps").map(FrameRate::from_json).transpose()?;
    let whole = p.bool("allFrames", false)?;
    let (mut frames, mut from, mut rate, mut plays): (Vec<(At, Ticks)>, Ticks, Option<FrameRate>, u32) = (Vec::new(), 0, None, 0);
    let mut steps = |rate: FrameRate, from: Ticks, to: Ticks| -> Result<(), String> {
        let n = rate.frame_count(to - from).max(1);
        if n > MAX_EXPORT {
            return Err(format!("The export has {n} frames. The limit is {MAX_EXPORT}."));
        }
        frames.extend((0..n).map(|k| (At::Time(from + rate.frame_start(k)), rate.frame_start(k + 1) - rate.frame_start(k))));
        Ok(())
    };
    match &state.timeline {
        Timeline::None => frames.push((At::Index(0), SECOND / 10)),
        Timeline::Frames(a) => {
            plays = a.plays;
            if constant || fps.is_some() {
                let r = fps.unwrap_or_else(|| natural_rate(a));
                rate = Some(r);
                steps(r, 0, a.duration())?;
            } else {
                frames.extend(a.frames.iter().enumerate().map(|(i, f)| (At::Index(i), f.delay)));
            }
        }
        Timeline::Video(v) => {
            plays = v.plays;
            let r = fps.unwrap_or(v.rate);
            rate = Some(r);
            let (a, b) = if whole { (0, v.duration) } else { v.work };
            from = a;
            steps(r, a, b)?;
        }
    }
    if let Some(n) = p.get("plays") {
        plays = n.as_u64().filter(|n| *n <= 65_535).ok_or("`plays` must be a whole number between 0 and 65535. 0 means forever.")? as u32;
    }
    let mut size = scaled_size(session.doc.w, session.doc.h, p.f32("scale", 100.0, 1.0..=1600.0)? as f64 / 100.0);
    // `max_w` is the name in the older version of the GIF export.
    let key = if p.has("maxWidth") { "maxWidth" } else { "max_w" };
    let max = p.u32(key, 0, 0..=16_384)?;
    if max > 0 && size.0 > max {
        size = scaled_size(size.0, size.1, max as f64 / size.0 as f64);
    }
    Ok(Plan { frames, size, plays, from, rate, job: state.job.clone() })
}

fn draw(session: &StudioSession, plan: &Plan, mut sink: impl FnMut(usize, Surface) -> Result<(), String>) -> Result<(), String> {
    let list: Vec<At> = plan.frames.iter().map(|f| f.0).collect();
    let Some(job) = &plan.job else { return render_frames(session, &list, Some(plan.size), sink) };
    job.total.store(list.len(), Ordering::Relaxed);
    render_frames(session, &list, Some(plan.size), |i, s| {
        job.check()?;
        sink(i, s)?;
        job.done.store(i + 1, Ordering::Relaxed);
        Ok(())
    })
}

/// The progress of an export that runs in the background.
#[derive(Default)]
pub struct Job {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
}

const CANCELLED: &str = "The export was cancelled";

impl Job {
    /// Gives an error after the caller cancelled the export.
    pub fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
    }
}

/// A copy of the session for [`run_job`], without the undo steps. Another thread can use it while
/// the user continues to edit.
pub fn snapshot(session: &StudioSession) -> StudioSession {
    let mut s = *super::render::tables_of(session);
    s.doc = session.doc.clone_doc();
    s.v5.motion = session.v5.motion.synced(session);
    (s.io, s.title, s.path) = (session.io.clone(), session.title.clone(), session.path.clone());
    s.timeline.out_path = session.timeline.out_path.clone();
    s
}

/// The command of a job: the parameter `command`, or the command for the ending of `path`.
fn job_command(p: Params) -> Result<&'static str, String> {
    const LIST: &[(&str, &[&str])] = &[
        ("file.export.exportGif", &["gif"]),
        ("file.export.exportApng", &["apng", "png"]),
        ("file.export.exportWebpAnimation", &["webp"]),
        ("file.export.exportAvi", &["avi"]),
        ("file.export.exportMov", &["mov"]),
        ("file.export.exportY4m", &["y4m"]),
        ("file.export.exportVideo", &["mp4", "webm"]),
        ("file.export.exportAudio", &["wav"]),
        ("file.export.exportImageSequence", &[]),
        ("file.export.exportSpriteSheet", &[]),
    ];
    if let Some(id) = p.str("command")? {
        return LIST.iter().map(|c| c.0).find(|c| *c == id).ok_or_else(|| format!("`{id}` is not an export of the timeline"));
    }
    let path = p.str("path")?.ok_or("The export needs `path` or `command`")?;
    let ending = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    LIST.iter().find(|c| c.1.contains(&ending.as_str())).map(|c| c.0).ok_or_else(|| format!("No export of the timeline writes `.{ending}` files"))
}

/// Runs one export command to its end. `progress` gets the number of finished frames and of all
/// frames on the thread of the caller. It cancels the export with `false`. The total is 0 until
/// the export knows it. The parameters are the parameters of the command, and `command` with its
/// id. A cancelled export of one file leaves no file, because the file gets its name at the end.
pub fn run_job(mut session: StudioSession, params: Value, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Value, String> {
    let id = job_command(Params(&params))?;
    if !progress(0, 0) {
        return Err(CANCELLED.into());
    }
    let job = Arc::new(Job::default());
    session.v5.motion.job = Some(job.clone());
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| super::commands::dispatch(&mut session, id, Params(&params)));
        while !worker.is_finished() {
            if !progress(job.done.load(Ordering::Relaxed), job.total.load(Ordering::Relaxed)) {
                job.cancel.store(true, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let result = worker.join().unwrap_or_else(|_| Err("The export stopped because of an internal error".into()));
        if result.is_ok() {
            let total = job.total.load(Ordering::Relaxed);
            progress(total, total);
        }
        result
    })
}

/// Draws the frames and encodes them in parallel, in groups.
fn draw_encoded(session: &StudioSession, plan: &Plan, encode: impl Fn(Surface) -> Result<Vec<u8>, String> + Sync) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::with_capacity(plan.frames.len());
    let mut group: Vec<Surface> = Vec::new();
    let last = plan.frames.len().saturating_sub(1);
    draw(session, plan, |i, s| {
        group.push(s);
        if group.len() == 8 || i == last {
            let parts: Vec<Result<Vec<u8>, String>> = std::mem::take(&mut group).into_par_iter().map(&encode).collect();
            for p in parts {
                out.push(p?);
            }
        }
        Ok(())
    })?;
    Ok(out)
}

fn choice<'a>(p: Params<'a>, key: &str, options: &[&'static str], default: usize) -> Result<usize, String> {
    match p.str(key)? {
        None => Ok(default),
        Some(s) => options.iter().position(|o| o.eq_ignore_ascii_case(s)).ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", "))),
    }
}

pub const DITHERS: &[&str] = &["floydSteinberg", "ordered", "none"];
pub const PALETTES: &[&str] = &["local", "global"];

pub fn gif_bytes(session: &StudioSession, state: &State, p: Params) -> Result<(Vec<u8>, usize), String> {
    let plan = plan(session, state, p, false)?;
    let options = gif::Options {
        colors: p.u32("colors", 256, 2..=256)? as usize,
        dither: [gif::Dither::FloydSteinberg, gif::Dither::Ordered, gif::Dither::None][choice(p, "dither", DITHERS, 0)?],
        amount: p.f32("ditherAmount", 100.0, 0.0..=100.0)? / 100.0,
        global: choice(p, "palette", PALETTES, 0)? == 1,
        matte: p.has("matte").then(|| p.color("matte", Rgba8::white())).transpose()?.map(|c| [c.r, c.g, c.b]),
        transparency: p.bool("transparency", true)?,
        tolerance: p.u32("lossy", 0, 0..=100)? as u8,
        plays: plan.plays,
    };
    // Each frame starts at the nearest 1/100 s. So the sum of the delays has no drift. A viewer
    // plays delays below 2/100 s too slowly, so the frames in between are left out.
    let shortest = p.u32("minDelay", 2, 1..=100)? as i64;
    let at = |t: Ticks| scale_round(t, 100, SECOND);
    let (mut kept, mut starts, mut t): (Vec<(At, Ticks)>, Vec<i64>, Ticks) = (Vec::new(), Vec::new(), 0);
    for f in &plan.frames {
        if starts.last().is_none_or(|s| at(t) - s >= shortest) {
            kept.push(*f);
            starts.push(at(t));
        }
        t += f.1;
    }
    let end = at(t);
    let plan = Plan { frames: kept, ..plan };
    let mut e = gif::Encoder::new(options);
    draw(session, &plan, |i, s| e.push(s, (starts.get(i + 1).copied().unwrap_or(end) - starts[i]).max(0) as u32))?;
    let bytes = e.finish()?;
    Ok((bytes, plan.frames.len()))
}

pub fn anim_bytes(session: &StudioSession, state: &State, p: Params, kind: anim::Kind) -> Result<(Vec<u8>, usize), String> {
    let plan = plan(session, state, p, false)?;
    let mut e = anim::Encoder::new(kind, plan.plays);
    draw(session, &plan, |i, s| e.push(s, plan.frames[i].1))?;
    let n = e.frames();
    Ok((e.finish()?, n))
}

fn matte(p: Params) -> Result<[u8; 3], String> {
    let c = p.color("matte", Rgba8::white())?;
    Ok([c.r, c.g, c.b])
}

/// The mix of all sounds for the time of the export. `None` when the timeline has no sound.
fn sound(state: &State, plan: &Plan, p: Params) -> Result<Option<files::Pcm>, String> {
    if state.audio.iter().all(|c| c.mute) || !p.bool("sound", true)? {
        return Ok(None);
    }
    let rate = p.u32("sampleRate", 48_000, 8_000..=65_535)?;
    let mut s = audio::mix(state, plan.from, plan.from + plan.duration(), rate)?;
    audio::limit(&mut s, 2, rate, 0.989);
    Ok(Some(files::Pcm { rate, data: audio::to_bytes(&s, Format::I16, true) }))
}

pub fn avi_bytes(session: &StudioSession, state: &State, p: Params) -> Result<(Vec<u8>, usize), String> {
    let plan = plan(session, state, p, true)?;
    let (quality, matte) = (p.u32("quality", 90, 1..=100)? as u8, matte(p)?);
    let frames = draw_encoded(session, &plan, |mut s| {
        files::flatten(&mut s, matte);
        files::jpeg(&s, quality)
    })?;
    let rate = plan.rate.unwrap_or_default();
    Ok((files::avi(&frames, plan.size, rate, sound(state, &plan, p)?.as_ref())?, frames.len()))
}

pub fn mov_bytes(session: &StudioSession, state: &State, p: Params) -> Result<(Vec<u8>, usize), String> {
    let plan = plan(session, state, p, false)?;
    let (quality, matte) = (p.u32("quality", 90, 1..=100)? as u8, matte(p)?);
    let is_png = choice(p, "codec", &["jpeg", "png"], 0)? == 1;
    let frames = draw_encoded(session, &plan, |mut s| {
        if is_png {
            return Ok(png::encode_as(&s, png::Color::Rgba, 4));
        }
        files::flatten(&mut s, matte);
        files::jpeg(&s, quality)
    })?;
    let delays: Vec<Ticks> = plan.frames.iter().map(|f| f.1).collect();
    Ok((files::mov(&frames, plan.size, &delays, plan.rate, is_png, sound(state, &plan, p)?.as_ref())?, frames.len()))
}

pub fn y4m_bytes(session: &StudioSession, state: &State, p: Params) -> Result<(Vec<u8>, usize), String> {
    let plan = plan(session, state, p, true)?;
    let bytes = plan.frames.len() as u64 * plan.size.0 as u64 * plan.size.1 as u64 * 3;
    if bytes > 8 << 30 {
        return Err("The Y4M file would be larger than 8 GB".into());
    }
    let (matte, full) = (matte(p)?, choice(p, "chroma", &["420", "444"], 0)? == 1);
    let frames = draw_encoded(session, &plan, |mut s| {
        files::flatten(&mut s, matte);
        Ok(files::y4m_frame(&s, full))
    })?;
    let mut out = files::y4m_header(plan.size, plan.rate.unwrap_or_default(), full);
    frames.iter().for_each(|f| out.extend_from_slice(f));
    Ok((out, frames.len()))
}

/// Replaces `####` or `%04d` in a file name with a number.
pub fn numbered(pattern: &str, n: usize) -> Result<String, String> {
    if let Some(i) = pattern.find('#') {
        let width = pattern[i..].bytes().take_while(|b| *b == b'#').count();
        return Ok(format!("{}{n:0width$}{}", &pattern[..i], &pattern[i + width..]));
    }
    if let Some(i) = pattern.find('%') {
        let digits: String = pattern[i + 1..].chars().take_while(char::is_ascii_digit).collect();
        let rest = &pattern[i + 1 + digits.len()..];
        if let (Some(rest), width) = (rest.strip_prefix('d'), digits.parse::<usize>().unwrap_or(0)) {
            if width <= 12 {
                return Ok(format!("{}{n:0width$}{rest}", &pattern[..i]));
            }
        }
    }
    Err("The file name needs a place for the number, for example `frame_####.png` or `frame_%04d.png`".into())
}

pub fn sequence(session: &mut StudioSession, state: &State, p: Params) -> Result<Value, String> {
    let pattern = session.output_path(p.0, "frame_####.png");
    let name = pattern.file_name().and_then(|n| n.to_str()).ok_or("`path` must have a file name")?.to_string();
    let folder = pattern.parent().map(Path::to_path_buf).unwrap_or_default();
    let jpeg = matches!(pattern.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("jpg" | "jpeg"));
    let start = p.u32("start", 1, 0..=1_000_000)? as usize;
    numbered(&name, start)?;
    let (quality, matte) = (p.u32("quality", 90, 1..=100)? as u8, matte(p)?);
    let plan = plan(session, state, p, false)?;
    let mut first = PathBuf::new();
    let mut bytes = 0;
    let io = &session.io;
    let mut last = PathBuf::new();
    draw(session, &plan, |i, mut s| {
        let data = if jpeg {
            files::flatten(&mut s, matte);
            files::jpeg(&s, quality)?
        } else {
            png::encode(&s, 6)
        };
        bytes += data.len();
        last = io.write(folder.join(numbered(&name, start + i)?), &data)?;
        if i == 0 {
            first = last.clone();
        }
        Ok(())
    })?;
    Ok(
        json!({"files": plan.frames.len(), "first": first.display().to_string(), "last": last.display().to_string(), "bytes": bytes, "width": plan.size.0, "height": plan.size.1}),
    )
}

pub fn sprite_sheet(session: &mut StudioSession, state: &State, p: Params) -> Result<Value, String> {
    let path = session.output_path(p.0, "sprites.png");
    let plan = plan(session, state, p, false)?;
    let (n, (w, h)) = (plan.frames.len() as u32, plan.size);
    let columns = match p.u32("columns", 0, 0..=1000)? {
        0 => (n as f64 * h as f64 / w as f64).sqrt().ceil().max(1.0) as u32,
        c => c,
    }
    .min(n);
    let gap = p.u32("padding", 0, 0..=256)?;
    let rows = n.div_ceil(columns);
    let (sw, sh) = (columns as u64 * (w + gap) as u64 - gap as u64, rows as u64 * (h + gap) as u64 - gap as u64);
    if sw > 16_384 || sh > 16_384 {
        return Err(format!("The sheet would have {sw} x {sh} pixels. The limit is 16384 on each side. Use a smaller scale."));
    }
    let mut sheet = Surface::blank(sw as u32, sh as u32);
    let mut list = Vec::new();
    let mut t = 0;
    draw(session, &plan, |i, s| {
        let (x, y) = ((i as u32 % columns) * (w + gap), (i as u32 / columns) * (h + gap));
        for row in 0..h as usize {
            let to = ((y as usize + row) * sw as usize + x as usize) * 4;
            sheet.data[to..to + w as usize * 4].copy_from_slice(&s.data[row * w as usize * 4..][..w as usize * 4]);
        }
        let ms = |t: Ticks| scale_round(t, 1000, SECOND);
        let end = t + plan.frames[i].1;
        list.push(json!({"filename": format!("frame_{:04}", i + 1), "frame": {"x": x, "y": y, "w": w, "h": h}, "rotated": false, "trimmed": false,
            "spriteSourceSize": {"x": 0, "y": 0, "w": w, "h": h}, "sourceSize": {"w": w, "h": h}, "duration": ms(end) - ms(t)}));
        t = end;
        Ok(())
    })?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("sprites.png").to_string();
    let data = json!({"frames": list, "meta": {"image": name, "format": "RGBA8888", "size": {"w": sw, "h": sh}, "scale": "1"}});
    let written = session.io.write(&path, &png::encode(&sheet, 6))?;
    let text = serde_json::to_vec_pretty(&data).map_err(|e| e.to_string())?;
    let list = session.io.write(path.with_extension("json"), &text)?;
    Ok(
        json!({"path": written.display().to_string(), "data": list.display().to_string(), "frames": n, "columns": columns, "rows": rows, "width": sw, "height": sh}),
    )
}

pub fn wav(session: &mut StudioSession, state: &State, p: Params) -> Result<Value, String> {
    let path = session.output_path(p.0, "sound.wav");
    if state.audio.is_empty() {
        return Err("The timeline has no sound. Use `timeline.importAudio` first.".into());
    }
    let rate = p.u32("sampleRate", 48_000, 8_000..=192_000)?;
    let format = [Format::I16, Format::I24, Format::F32][choice(p, "format", &["16", "24", "float"], 0)?];
    let end = state.audio.iter().map(|c| c.start + c.duration).max().unwrap_or(0).max(state.duration());
    let mut s = audio::mix(state, 0, end, rate)?;
    if p.bool("limiter", true)? {
        audio::limit(&mut s, 2, rate, 0.989);
    }
    let bytes = audio::write_wav(&s, rate, 2, format, p.bool("dither", true)?)?;
    state.check_job()?;
    let written = session.io.write(path, &bytes)?;
    Ok(json!({"path": written.display().to_string(), "bytes": bytes.len(), "sampleRate": rate, "channels": 2, "duration": to_seconds(end)}))
}

static TEMP: AtomicU64 = AtomicU64::new(0);

fn temp(session: &StudioSession, ext: &str) -> PathBuf {
    let name = format!("rattlecraft_{}_{}.{ext}", crate::studio5::clock::process_id(), TEMP.fetch_add(1, Ordering::Relaxed));
    session.io.default_output(&name)
}

/// Runs a program without a shell. `feed` writes its input. The program stops after `limit`.
fn run(program: &str, args: &[String], limit: Duration, feed: impl FnOnce(&mut dyn Write) -> Result<(), String>) -> Result<Vec<u8>, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start `{program}`: {e}. Install ffmpeg, or export AVI, MOV or Y4M."))?;
    let (Some(mut input), Some(mut out), Some(mut err)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return Err(format!("Cannot connect to `{program}`"));
    };
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        // The limit protects the memory when the output has no end.
        let _ = out.by_ref().take(8 << 30).read_to_end(&mut v);
        v
    });
    let errors = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.by_ref().take(64 << 10).read_to_end(&mut v);
        let _ = std::io::copy(&mut err, &mut std::io::sink());
        String::from_utf8_lossy(&v).trim().to_string()
    });
    let child = Arc::new(std::sync::Mutex::new(child));
    let (done, watch) = mpsc::channel::<()>();
    let guard = child.clone();
    let watchdog = std::thread::spawn(move || {
        let late = watch.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
        if late {
            let _ = guard.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
        late
    });
    let fed = feed(&mut input);
    drop(input);
    let data = reader.join().unwrap_or_default();
    let text = errors.join().unwrap_or_default();
    let _ = done.send(());
    let late = watchdog.join().unwrap_or(false);
    let status = child.lock().unwrap_or_else(|e| e.into_inner()).wait().map_err(|e| format!("`{program}` failed: {e}"))?;
    if late {
        return Err(format!("`{program}` did not finish in {} seconds", limit.as_secs()));
    }
    if !status.success() {
        return Err(format!("`{program}` failed: {}", if text.is_empty() { status.to_string() } else { text }));
    }
    fed?;
    Ok(data)
}

fn external(session: &StudioSession) -> Result<(), String> {
    if session.io.allows_external_process() { Ok(()) } else { Err(format!("{}. Export AVI, MOV or Y4M.", session.io.external_process_error())) }
}

/// The path as an argument. The prefix prevents that a name is read as an option or a protocol.
fn file_argument(p: &Path) -> Result<String, String> {
    let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().map_err(|e| e.to_string())?.join(p) };
    Ok(format!("file:{}", p.to_str().ok_or("The path has characters that are not valid")?))
}

pub const VIDEO_FORMATS: &[&str] = &["mp4", "webm", "prores"];

/// The encoders for MP4: the one of this program, or the program ffmpeg.
pub const ENCODERS: &[&str] = &["internal", "ffmpeg"];

/// Writes an MP4 file with H.264 and without another program. The file has no sound.
fn mp4(session: &mut StudioSession, state: &State, p: Params) -> Result<Value, String> {
    let target = session.output_path(p.0, "video.mp4");
    session.io.resolve_write(&target)?;
    let (quality, matte) = (p.u32("quality", 80, 1..=100)?, matte(p)?);
    let plan = plan(session, state, p, true)?;
    let rate = plan.rate.unwrap_or_default();
    let mut e = h264::Encoder::new(plan.size.0, plan.size.1, (rate.num(), rate.den()), quality)?;
    draw(session, &plan, |_, mut s| {
        files::flatten(&mut s, matte);
        e.push(&s.data, s.w)
    })?;
    let stream = e.finish()?;
    let bytes = h264::mp4::write(&stream)?;
    state.check_job()?;
    let written = session.io.write(target, &bytes)?;
    let mut out = json!({"path": written.display().to_string(), "bytes": bytes.len(), "frames": plan.frames.len(), "encoder": "internal", "fps": rate.fps(),
        "width": stream.width, "height": stream.height, "duration": to_seconds(plan.duration())});
    if p.bool("sound", true)? && state.audio.iter().any(|c| !c.mute) {
        out["warning"] = json!("The MP4 file has no sound. Select MOV or AVI, or the encoder ffmpeg, for a video with sound.");
    }
    Ok(out)
}

/// Writes MP4, WebM or ProRes. Only MP4 is possible without the program ffmpeg.
pub fn ffmpeg_export(session: &mut StudioSession, state: &State, p: Params) -> Result<Value, String> {
    // Without `format`, the ending of the file name decides.
    let ending = p.str("path")?.and_then(|s| Path::new(s).extension()).and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let usual = match ending.as_str() {
        "webm" => 1,
        "mov" => 2,
        _ => 0,
    };
    let format = choice(p, "format", VIDEO_FORMATS, usual)?;
    if format == 0 && choice(p, "encoder", ENCODERS, 0)? == 0 {
        return mp4(session, state, p);
    }
    external(session)?;
    let ext = ["mp4", "webm", "mov"][format];
    let target = session.output_path(p.0, &format!("video.{ext}"));
    session.io.resolve_write(&target)?;
    let quality = p.u32("quality", 80, 1..=100)?;
    let limit = Duration::from_secs(p.u32("timeLimit", 1800, 1..=86_400)? as u64);
    let matte = matte(p)?;
    let plan = plan(session, state, p, true)?;
    let rate = plan.rate.unwrap_or_default();
    let listed =
        String::from_utf8_lossy(&run("ffmpeg", &["-hide_banner".into(), "-encoders".into()], Duration::from_secs(20), |_| Ok(()))?).into_owned();
    let has = |n: &str| listed.lines().any(|l| l.split_whitespace().nth(1) == Some(n));
    let wanted: &[&str] = match format {
        0 => &["libx264", "libopenh264", "mpeg4"],
        1 => &["libvpx-vp9", "libvpx"],
        _ => &["prores_ks", "prores"],
    };
    let encoder = *wanted.iter().find(|n| has(n)).ok_or_else(|| format!("This ffmpeg has none of these encoders: {}", wanted.join(", ")))?;
    let text = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    let mut args = text(&["-y", "-hide_banner", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"]);
    args.push(format!("{}x{}", plan.size.0, plan.size.1));
    args.extend(["-r".into(), format!("{}/{}", rate.num(), rate.den()), "-i".into(), "pipe:0".into()]);
    let wav = match sound(state, &plan, p)? {
        Some(s) => {
            let samples: Vec<f32> = s.data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0).collect();
            let file = session.io.write(temp(session, "wav"), &audio::write_wav(&samples, s.rate, 2, Format::I16, false)?)?;
            args.extend(["-i".into(), file_argument(&file)?]);
            Some(file)
        }
        None => None,
    };
    args.extend(text(&["-c:v", encoder]));
    let crf = |best: u32, worst: u32| (worst - (worst - best) * quality / 100).to_string();
    match format {
        0 => {
            // This pixel format needs an even width and height.
            args.extend(text(&["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2", "-pix_fmt", "yuv420p", "-movflags", "+faststart"]));
            if encoder == "libx264" {
                args.extend(["-crf".into(), crf(10, 40)]);
            }
            args.extend(text(&["-c:a", "aac", "-b:a", "192k"]));
        }
        1 => args.extend(["-pix_fmt".into(), "yuva420p".into(), "-b:v".into(), "0".into(), "-crf".into(), crf(12, 55)]),
        _ => args.extend(text(&["-pix_fmt", "yuva444p10le", "-profile:v", "4", "-c:a", "pcm_s16le"])),
    }
    let out = temp(session, ext);
    args.push(file_argument(&out)?);
    let result = run("ffmpeg", &args, limit, |input| {
        draw(session, &plan, |_, mut s| {
            if format == 0 {
                files::flatten(&mut s, matte);
            }
            input.write_all(&s.data).map_err(|e| format!("ffmpeg stopped too early: {e}"))
        })
    });
    if let Some(w) = wav {
        let _ = session.io.remove_file(w);
    }
    let bytes = result.and_then(|_| session.io.read(&out));
    let _ = session.io.remove_file(&out);
    let bytes = bytes?;
    let written = session.io.write(target, &bytes)?;
    Ok(json!({"path": written.display().to_string(), "bytes": bytes.len(), "frames": plan.frames.len(), "encoder": encoder, "fps": rate.fps(),
        "width": plan.size.0, "height": plan.size.1, "duration": to_seconds(plan.duration())}))
}

/// The pictures of an animated file, with their delays and the number of plays.
pub fn read_animation(bytes: &[u8]) -> Result<(Vec<(Surface, Ticks)>, u32), String> {
    let cursor = std::io::Cursor::new(bytes);
    let bad = |e: image::ImageError| format!("Cannot read the animation: {e}");
    let find = |mark: &[u8]| bytes.windows(mark.len()).position(|w| w == mark).map(|i| i + mark.len());
    let word = |at: Option<usize>| at.and_then(|i| bytes.get(i..i + 2)).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
    let (frames, plays) = if bytes.starts_with(b"GIF8") {
        let d = image::codecs::gif::GifDecoder::new(cursor).map_err(bad)?;
        (d.into_frames(), word(find(b"NETSCAPE2.0\x03\x01")).map_or(1, |n| if n == 0 { 0 } else { n + 1 }))
    } else if bytes.starts_with(&png::SIGNATURE) {
        let d = image::codecs::png::PngDecoder::new(cursor).map_err(bad)?;
        if !d.is_apng().map_err(bad)? {
            return Err("This PNG file has no animation".into());
        }
        let plays = find(b"acTL").and_then(|i| bytes.get(i + 4..i + 8)).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        (d.apng().map_err(bad)?.into_frames(), plays)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let d = image::codecs::webp::WebPDecoder::new(cursor).map_err(bad)?;
        if !d.has_animation() {
            return Err("This WebP file has no animation".into());
        }
        (d.into_frames(), word(find(b"ANIM").map(|i| i + 8)).unwrap_or(0))
    } else {
        return Err("The file must be an animated GIF, APNG or WebP".into());
    };
    let mut out: Vec<(Surface, Ticks)> = Vec::new();
    for f in frames {
        let f = f.map_err(bad)?;
        let (n, d) = f.delay().numer_denom_ms();
        let delay = scale_round(n as i64, SECOND / 1000, d.max(1) as i64);
        let img = f.into_buffer();
        let (w, h) = (img.width(), img.height());
        super::frames::check_layers(out.len() + 1, w, h)?;
        out.push((Surface { w, h, fmt: crate::rt_core::color::PixelFormat::rgba8(), data: img.into_raw() }, delay));
    }
    if out.is_empty() { Err("The animation has no frames".into()) } else { Ok((out, plays)) }
}

/// Reads a video file with ffmpeg.
pub fn read_video(session: &StudioSession, path: &str, p: Params) -> Result<(Media, FrameRate), String> {
    external(session)?;
    let file = session.io.resolve_read(path)?;
    let input = file_argument(&file)?;
    let text = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    let mut args = text(&[
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,r_frame_rate",
        "-of",
        "json",
    ]);
    args.push(input.clone());
    let info: Value =
        serde_json::from_slice(&run("ffprobe", &args, Duration::from_secs(30), |_| Ok(()))?).map_err(|e| format!("ffprobe gave no data: {e}"))?;
    let s = &info["streams"][0];
    let (w, h) = (s["width"].as_u64().unwrap_or(0), s["height"].as_u64().unwrap_or(0));
    if w == 0 || h == 0 || w > 16_384 || h > 16_384 {
        return Err("The file has no video picture".into());
    }
    let rate = match p.get("fps") {
        Some(v) => FrameRate::from_json(v)?,
        None => FrameRate::from_json(&s["r_frame_rate"]).unwrap_or_default(),
    };
    let max = p.u32("maxFrames", 600, 1..=20_000)?;
    let mut args = text(&["-v", "error", "-protocol_whitelist", "file"]);
    let start = p.f32("start", 0.0, 0.0..=360_000.0)?;
    args.extend(["-ss".into(), start.to_string(), "-i".into(), input, "-an".into(), "-r".into(), format!("{}/{}", rate.num(), rate.den())]);
    args.extend(["-frames:v".into(), max.to_string()]);
    args.extend(text(&["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]));
    if w * h * 4 * max as u64 > 8 << 30 {
        return Err("The video needs more than 8 GB. Use a smaller `maxFrames`.".into());
    }
    let raw = run("ffmpeg", &args, Duration::from_secs(p.u32("timeLimit", 600, 1..=86_400)? as u64), |_| Ok(()))?;
    let size = (w * h * 4) as usize;
    let fmt = crate::rt_core::color::PixelFormat::rgba8();
    let frames: Vec<(Ticks, Arc<Vec<u8>>)> = raw
        .par_chunks_exact(size)
        .enumerate()
        .map(|(i, d)| {
            let s = Surface { w: w as u32, h: h as u32, fmt, data: d.to_vec() };
            (rate.frame_start(i as i64 + 1) - rate.frame_start(i as i64), Arc::new(png::encode(&s, 2)))
        })
        .collect();
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("Video").to_string();
    Ok((Media::new(name, w as u32, h as u32, frames)?, rate))
}
