//! Photoshop action files (`.atn`).

use super::model::{ActionSet, Library};

pub fn is_atn(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0, 0, 0, 16])
}

pub fn read(_bytes: &[u8]) -> Result<(Library, Vec<String>), String> {
    Err("not yet".into())
}

pub fn write(_set: &ActionSet) -> Result<(Vec<u8>, Vec<String>), String> {
    Err("not yet".into())
}
