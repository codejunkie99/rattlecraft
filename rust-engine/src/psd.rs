//! Thin safe-Rust adapter (`#![forbid(unsafe_code)]`) delegating layered Adobe Photoshop
//! PSD (`8BPS` v1 + PackBits RLE) encoding/decoding directly to pure Rattle `rt_core::psd`
//! (`crates/psd/src/lib.rt`).

use crate::rt_core::doc::Document;

/// Encodes a layered `Document` as a real Adobe Photoshop `.psd` file (`8BPS` v1, RLE compressed).
pub fn encode_psd(doc: &Document) -> Vec<u8> {
    crate::rt_core::psd::encode_psd(doc)
}

/// Decodes a layered Adobe Photoshop `.psd` file (`8BPS` v1) into a `Document`.
pub fn decode_psd(data: &[u8]) -> Result<Document, String> {
    crate::rt_core::psd::decode_psd(data)
        .ok_or_else(|| "Invalid or unsupported PSD file (expected 8BPS v1 8-bit)".into())
}
