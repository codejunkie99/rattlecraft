//! Sound: WAV files, sample rate conversion, the mix of all clips, and data for a waveform.

use std::sync::Arc;

use rayon::prelude::*;

use super::state::State;
use super::time::{MAX_TIME, SECOND, Ticks, gcd, scale_round};

/// Samples in memory: interleaved 32-bit floating point.
pub struct Sound {
    pub name: String,
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

/// The largest number of samples of one sound: 2 hours of stereo sound at 48 kHz.
pub const MAX_SAMPLES: usize = 2 * 3600 * 48_000 * 2;

impl Sound {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }

    pub fn duration(&self) -> Ticks {
        scale_round(self.frames() as i64, SECOND, self.rate.max(1) as i64)
    }
}

/// A sound on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    pub id: u32,
    pub name: String,
    pub sound: u32,
    /// The in point on the timeline.
    pub start: Ticks,
    /// The source time at the in point.
    pub offset: Ticks,
    pub duration: Ticks,
    pub gain_db: f64,
    /// -1 is left, 1 is right.
    pub pan: f64,
    pub fade_in: Ticks,
    pub fade_out: Ticks,
    pub mute: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    I16,
    I24,
    F32,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// Reads a WAV file: PCM with 8, 16, 24 or 32 bits, or floating point with 32 or 64 bits. A data
/// size that is wrong, because a recorder stopped too early, ends at the end of the file.
pub fn read_wav(name: &str, b: &[u8]) -> Result<Sound, String> {
    let bad = |what: &str| format!("This WAV file is not valid: {what}");
    if b.len() < 12 || !(&b[..4] == b"RIFF" || &b[..4] == b"RF64") || &b[8..12] != b"WAVE" {
        return Err(bad("it has no RIFF header"));
    }
    let (mut format, mut data): (Option<(u16, u16, u32, u16)>, Option<&[u8]>) = (None, None);
    let mut at = 12;
    while at + 8 <= b.len() && data.is_none() {
        let size = u32_at(b, at + 4).ok_or_else(|| bad("a chunk is cut off"))? as usize;
        let body = &b[at + 8..b.len().min((at + 8).saturating_add(size))];
        match &b[at..at + 4] {
            b"fmt " => {
                let get = || -> Option<(u16, u16, u32, u16)> {
                    let mut tag = u16_at(body, 0)?;
                    if tag == 0xfffe {
                        // The extensible form has the real format at the start of a GUID.
                        tag = u16_at(body, 24)?;
                    }
                    Some((tag, u16_at(body, 2)?, u32_at(body, 4)?, u16_at(body, 14)?))
                };
                format = Some(get().ok_or_else(|| bad("the format is cut off"))?);
            }
            b"data" => data = Some(body),
            _ => {}
        }
        at = (at + 8).saturating_add(size).saturating_add(size & 1);
    }
    let (tag, channels, rate, bits) = format.ok_or_else(|| bad("it has no format"))?;
    let data = data.ok_or_else(|| bad("it has no data"))?;
    if channels == 0 || channels > 64 || !(100..=1_000_000).contains(&rate) {
        return Err(bad("the number of channels or the sample rate"));
    }
    let bytes = bits as usize / 8;
    if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64)) {
        return Err(format!("This WAV file has the format {tag} with {bits} bits. Only PCM and floating point are possible."));
    }
    let count = data.len() / (bytes * channels as usize) * channels as usize;
    if count > MAX_SAMPLES {
        return Err("The sound is too long".into());
    }
    let samples: Vec<f32> = data[..count * bytes]
        .par_chunks_exact(bytes)
        .map(|s| {
            let v = match (tag, bytes) {
                (1, 1) => (s[0] as f32 - 128.0) / 128.0,
                (1, 2) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32_768.0,
                (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                (1, _) => (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2_147_483_648.0) as f32,
                (_, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                _ => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
            };
            if v.is_finite() { v.clamp(-1000.0, 1000.0) } else { 0.0 }
        })
        .collect();
    Ok(Sound { name: name.into(), rate, channels, samples })
}

/// Triangular noise with a size of one step. The noise of a sample depends only on its position.
fn dither(i: usize) -> f64 {
    let hash = |n: u64| {
        let mut x = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    hash(i as u64 * 2 + 1) - hash(i as u64 * 2 + 2)
}

/// Converts samples to little-endian PCM or floating point.
pub fn to_bytes(samples: &[f32], format: Format, with_dither: bool) -> Vec<u8> {
    let noise = |i: usize| if with_dither { dither(i) } else { 0.0 };
    match format {
        Format::F32 => samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
        Format::I16 => samples
            .iter()
            .enumerate()
            .flat_map(|(i, s)| ((*s as f64 * 32_768.0 + noise(i)).round().clamp(-32_768.0, 32_767.0) as i16).to_le_bytes())
            .collect(),
        Format::I24 => samples
            .iter()
            .enumerate()
            .flat_map(|(i, s)| {
                let b = ((*s as f64 * 8_388_608.0 + noise(i)).round().clamp(-8_388_608.0, 8_388_607.0) as i32).to_le_bytes();
                [b[0], b[1], b[2]]
            })
            .collect(),
    }
}

/// The size field of a WAV file: `head` bytes, and samples with an even number of bytes. `None` if the file needs
/// more than 32 bits for this number.
pub fn riff_size(head: usize, samples: usize) -> Option<u32> {
    let size = head as u64 + samples as u64 + samples as u64 % 2;
    u32::try_from(size).ok()
}

pub fn write_wav(samples: &[f32], rate: u32, channels: u16, format: Format, with_dither: bool) -> Result<Vec<u8>, String> {
    let data = to_bytes(samples, format, with_dither);
    let (tag, bits) = match format {
        Format::I16 => (1u16, 16u16),
        Format::I24 => (1, 24),
        Format::F32 => (3, 32),
    };
    let size = riff_size(38, data.len()).ok_or("A WAV file cannot be larger than 4 GB")?;
    let align = channels * bits / 8;
    let mut out = Vec::with_capacity(data.len() + 46);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&18u32.to_le_bytes());
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * align as u32).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    Ok(out)
}

fn bessel(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-14 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// Changes the sample rate with a windowed sinc filter. The positions are exact fractions, so a
/// long sound does not drift.
pub fn resample(input: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    let count = resampled_frames(input.len() / channels.max(1), from, to);
    resample_part(input, channels, from, to, 0, count)
}

/// The number of frames after a change of the sample rate.
fn resampled_frames(frames: usize, from: u32, to: u32) -> usize {
    (frames as u64 * to as u64).div_ceil(from.max(1) as u64) as usize
}

/// The part of the result of [`resample`] that starts at the frame `first`. The samples are the
/// same as in the complete result.
fn resample_part(input: &[f32], channels: usize, from: u32, to: u32, first: usize, count: usize) -> Vec<f32> {
    if from == to || input.is_empty() || channels == 0 {
        let at = |i: usize| (i * channels).min(input.len());
        return input[at(first)..at(first + count)].to_vec();
    }
    let g = gcd(from as u64, to as u64);
    let (step, phases) = (from as u64 / g, to as u64 / g);
    let cutoff = (to as f64 / from as f64).min(1.0) * 0.96;
    const ZEROS: f64 = 24.0;
    let half = (ZEROS / cutoff).ceil() as i64;
    let window = bessel(9.0);
    // The weights for one phase: the source samples around the position, normalized to the sum 1.
    let weights = |phase: u64| -> Vec<f32> {
        let frac = phase as f64 / phases as f64;
        let w: Vec<f64> = (1 - half..=half)
            .map(|k| {
                let x = k as f64 - frac;
                let r = x / half as f64;
                if r.abs() >= 1.0 {
                    return 0.0;
                }
                let s = std::f64::consts::PI * x * cutoff;
                let sinc = if s.abs() < 1e-9 { 1.0 } else { s.sin() / s };
                sinc * bessel(9.0 * (1.0 - r * r).sqrt()) / window
            })
            .collect();
        let sum: f64 = w.iter().sum();
        w.iter().map(|v| (v / sum) as f32).collect()
    };
    let table: Option<Vec<Vec<f32>>> = (phases <= 4096).then(|| (0..phases).into_par_iter().map(weights).collect());
    let frames = (input.len() / channels) as i64;
    let mut out = vec![0.0f32; count * channels];
    out.par_chunks_mut(channels * 1024).enumerate().for_each(|(block, part)| {
        for (i, o) in part.chunks_exact_mut(channels).enumerate() {
            let position = (first + block * 1024 + i) as u64 * step;
            let (base, phase) = ((position / phases) as i64, position % phases);
            let own;
            let w: &[f32] = match &table {
                Some(t) => &t[phase as usize],
                None => {
                    own = weights(phase);
                    &own
                }
            };
            for (k, weight) in (base + 1 - half..).zip(w) {
                // The first and the last sample continue, so a constant signal stays constant.
                let at = k.clamp(0, frames - 1) as usize * channels;
                for (c, v) in o.iter_mut().enumerate() {
                    *v += weight * input[at + c];
                }
            }
        }
    });
    out
}

/// The sound of the timeline from the time `from` to the time `to`: stereo samples, left and right
/// in turn. The parts of a long sound fit together, so a preview can ask for one part after the
/// other. The result has no limiter: see [`limit`].
pub fn mix(state: &State, from: Ticks, to: Ticks, rate: u32) -> Result<Vec<f32>, String> {
    if !(1_000..=384_000).contains(&rate) {
        return Err("The sample rate must be between 1000 and 384000".into());
    }
    if from < 0 || to < from || to > MAX_TIME {
        return Err("The times of the sound are not valid".into());
    }
    if scale_round(to, rate as i64, SECOND) - scale_round(from, rate as i64, SECOND) > MAX_SAMPLES as i64 / 2 {
        return Err("The sound is too long".into());
    }
    Ok(mix_clips(&state.audio, |id| state.sounds.get(&id).cloned(), from, to, rate))
}

fn mix_clips(clips: &[AudioClip], sound: impl Fn(u32) -> Option<Arc<Sound>>, from: Ticks, to: Ticks, rate: u32) -> Vec<f32> {
    let index = |t: Ticks| scale_round(t, rate as i64, SECOND);
    // Both ends are positions on the timeline, so parts that follow each other have no gap.
    let count = (index(to) - index(from)).max(0) as usize;
    let mut out = vec![0.0f32; count * 2];
    for c in clips.iter().filter(|c| !c.mute) {
        let Some(s) = sound(c.sound) else { continue };
        let ch = s.channels.max(1) as usize;
        let gain = 10f64.powf(c.gain_db / 20.0);
        // The balance: the center keeps both sides, and one side fades when the sound moves away.
        let (left, right) = (gain * (1.0 - c.pan.max(0.0)), gain * (1.0 + c.pan.min(0.0)));
        let (length, offset, start) = (index(c.duration), index(c.offset), index(c.start) - index(from));
        let (fade_in, fade_out) = (index(c.fade_in), index(c.fade_out));
        // Only the samples that are inside the clip, the sound and the time range.
        let total = resampled_frames(s.frames(), s.rate, rate) as i64;
        let first = (-start).max(-offset).max(0);
        let last = length.min(count as i64 - start).min(total - offset);
        if first >= last {
            continue;
        }
        let data = resample_part(&s.samples, ch, s.rate, rate, (offset + first) as usize, (last - first) as usize);
        for (f, i) in data.chunks_exact(ch).zip(first..last) {
            let at = start + i;
            let mut fade = 1.0;
            if i < fade_in {
                fade *= i as f64 / fade_in as f64;
            }
            if length - i <= fade_out {
                fade *= (length - i) as f64 / (fade_out + 1) as f64;
            }
            let (l, r) = if ch == 1 { (f[0], f[0]) } else { down_mix(f) };
            out[at as usize * 2] += (l as f64 * left * fade) as f32;
            out[at as usize * 2 + 1] += (r as f64 * right * fade) as f32;
        }
    }
    out
}

/// Mixes the usual channel orders to stereo: left, right, center, bass, surround left and right.
fn down_mix(f: &[f32]) -> (f32, f32) {
    const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let get = |i: usize| f.get(i).copied().unwrap_or(0.0);
    if f.len() == 4 {
        return (f[0] + K * f[2], f[1] + K * f[3]);
    }
    (f[0] + K * get(2) + K * get(4) + K * get(6), f[1] + K * get(2) + K * get(5) + K * get(7))
}

/// Keeps all samples between -`ceiling` and `ceiling`. The gain goes down before a peak and comes
/// back after it, so the wave keeps its form.
pub fn limit(samples: &mut [f32], channels: usize, rate: u32, ceiling: f32) {
    let ahead = (rate as usize / 200).max(1);
    let frames = samples.len() / channels.max(1);
    let need: Vec<f32> = (0..frames)
        .map(|i| {
            let peak = samples[i * channels..][..channels].iter().fold(0.0f32, |p, s| p.max(s.abs()));
            if peak > ceiling { ceiling / peak } else { 1.0 }
        })
        .collect();
    if need.iter().all(|n| *n == 1.0) {
        return;
    }
    // The smallest gain in a window of 2 * ahead + 1 samples, then the mean of the same window.
    // Each mean has only values that are small enough for the sample in the center.
    let mut low = vec![1.0f32; frames];
    let mut queue: std::collections::VecDeque<usize> = Default::default();
    for i in 0..frames + ahead {
        if i < frames {
            while queue.back().is_some_and(|b| need[*b] >= need[i]) {
                queue.pop_back();
            }
            queue.push_back(i);
        }
        if i >= ahead {
            while queue.front().is_some_and(|f| f + 2 * ahead < i) {
                queue.pop_front();
            }
            low[i - ahead] = queue.front().map_or(1.0, |f| need[*f]);
        }
    }
    let mut sums = vec![0.0f64; frames + 1];
    for i in 0..frames {
        sums[i + 1] = sums[i] + low[i] as f64;
    }
    for i in 0..frames {
        let (a, b) = (i.saturating_sub(ahead), (i + ahead + 1).min(frames));
        let gain = (((sums[b] - sums[a]) / (b - a) as f64) as f32).min(need[i]);
        for s in &mut samples[i * channels..][..channels] {
            *s = (*s * gain).clamp(-ceiling, ceiling);
        }
    }
}

/// Lowest value, highest value and RMS value of each column of a waveform picture.
pub fn waveform(s: &Sound, from: usize, to: usize, columns: usize) -> Vec<[f32; 3]> {
    let ch = s.channels.max(1) as usize;
    let to = to.min(s.frames()).max(from.min(s.frames()));
    let n = to - from.min(to);
    (0..columns)
        .into_par_iter()
        .map(|c| {
            let (a, b) = (from + n * c / columns.max(1), from + n * (c + 1) / columns.max(1));
            let part = &s.samples[(a * ch).min(s.samples.len())..(b.max(a + 1) * ch).min(s.samples.len())];
            if part.is_empty() {
                return [0.0; 3];
            }
            let (lo, hi) = part.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
            let square: f64 = part.iter().map(|v| (*v as f64).powi(2)).sum();
            [lo, hi, (square / part.len() as f64).sqrt() as f32]
        })
        .collect()
}
