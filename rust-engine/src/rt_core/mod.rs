//! 1:1 Native Rust twin mechanically transpiled from our pure Anthropic Rattle crates.
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unreachable_patterns)]

pub mod shims {
    #[inline]
    pub fn fill_bytes(dst: &mut [u8], val: u8) {
        dst.fill(val);
    }

    #[inline]
    pub fn copy_run(buf: &mut [u8], src_start: usize, dst_start: usize, len: usize) {
        if len == 0 {
            return;
        }
        buf.copy_within(src_start..src_start + len, dst_start);
    }
}

pub mod geom;
pub mod color;
pub mod raster;
pub mod doc;
pub mod algo;
pub mod retouch;
pub mod protools;
pub mod colormode;
pub mod paint;
pub mod vector;
pub mod compose;
pub mod format;
pub mod psd;
pub mod presets;
pub mod engine;
