//! The frames of a video layer.
//!
//! Each frame is a PNG file in memory. So the frames are exact, and a long clip does not need
//! the memory of its raw pixels.

use std::sync::Arc;

use super::codec::png;
use super::time::Ticks;
use crate::rt_core::raster::Surface;

pub struct Media {
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// The first time of each frame. The first frame starts at 0.
    starts: Vec<Ticks>,
    duration: Ticks,
    frames: Vec<Arc<Vec<u8>>>,
}

impl Media {
    /// Creates the media from frames with their delays. All frames must have the size `w` x `h`.
    pub fn new(name: String, w: u32, h: u32, frames: Vec<(Ticks, Arc<Vec<u8>>)>) -> Result<Media, String> {
        if frames.is_empty() || w == 0 || h == 0 {
            return Err("A video layer needs at least one frame".into());
        }
        let mut starts = Vec::with_capacity(frames.len());
        let mut t: Ticks = 0;
        let mut files = Vec::with_capacity(frames.len());
        for (delay, file) in frames {
            starts.push(t);
            t = t.checked_add(delay.max(0)).filter(|t| *t <= super::time::MAX_TIME).ok_or("The video is longer than 100 hours")?;
            files.push(file);
        }
        Ok(Media { name, w, h, starts, duration: t, frames: files })
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn duration(&self) -> Ticks {
        self.duration
    }

    /// The compressed size of all frames in bytes.
    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|f| f.len()).sum()
    }

    /// The frame at a source time. The first and the last frame continue outside the media.
    pub fn frame_at(&self, t: Ticks) -> usize {
        self.starts.partition_point(|s| *s <= t).saturating_sub(1)
    }

    pub fn delay(&self, index: usize) -> Ticks {
        self.starts.get(index + 1).copied().unwrap_or(self.duration) - self.starts.get(index).copied().unwrap_or(self.duration)
    }

    pub fn file(&self, index: usize) -> Option<&Arc<Vec<u8>>> {
        self.frames.get(index)
    }

    pub fn frame(&self, index: usize) -> Result<Surface, String> {
        let file = self.frames.get(index).ok_or("This video frame does not exist")?;
        let s = png::decode(file, image::ImageFormat::Png, self.w as u64 * self.h as u64)?;
        if (s.w, s.h) == (self.w, self.h) { Ok(s) } else { Err("A video frame has a wrong size".into()) }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    /// A clip whose frame `i` has the gray value `10 * i`.
    pub fn gray_clip(w: u32, h: u32, delays: &[Ticks]) -> Media {
        let frame = |i: usize| {
            let v = (10 * i).min(255) as u8;
            Arc::new(png::encode(&Surface::new(w, h, Rgba8::new(v, v, v, 255)), 1))
        };
        Media::new("Clip".into(), w, h, delays.iter().enumerate().map(|(i, d)| (*d, frame(i))).collect()).unwrap()
    }

    #[test]
    fn a_source_time_selects_a_frame() {
        let m = gray_clip(3, 2, &[10, 5, 20]);
        assert_eq!([-5, 0, 9, 10, 14, 15, 34, 35, 999].map(|t| m.frame_at(t)), [0, 0, 0, 1, 1, 2, 2, 2, 2]);
        assert_eq!((m.duration(), m.delay(0), m.delay(1), m.delay(2)), (35, 10, 5, 20));
        assert_eq!(m.frame(2).unwrap().get_pixel(1, 1).r, 20);
        assert!(m.frame(3).is_err());
    }

    #[test]
    fn wrong_media_gives_an_error() {
        assert!(Media::new("x".into(), 2, 2, vec![]).is_err());
        assert!(Media::new("x".into(), 2, 2, vec![(super::super::time::MAX_TIME, Arc::default()), (1, Arc::default())]).is_err());
        let m = Media::new("x".into(), 2, 2, vec![(1, Arc::new(vec![1, 2, 3]))]).unwrap();
        assert!(m.frame(0).is_err());
        let small = png::encode(&Surface::new(1, 1, Rgba8::white()), 1);
        assert!(Media::new("x".into(), 2, 2, vec![(1, Arc::new(small))]).unwrap().frame(0).is_err(), "wrong size");
    }
}
