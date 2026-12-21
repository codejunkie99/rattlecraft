//! The built-in brushes and patterns.

use std::sync::Arc;

use super::tip::Pattern;

pub fn pattern(_name: &str) -> Option<Arc<Pattern>> {
    None
}

pub fn pattern_names() -> Vec<&'static str> {
    Vec::new()
}
