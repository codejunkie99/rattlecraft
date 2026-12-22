//! A clipboard in memory, for tests.

use std::sync::{Arc, Mutex, PoisonError};

use crate::event::ClipboardContent;

/// The clipboard of the system for a test. All clones have the same contents.
#[derive(Clone, Default)]
pub struct MemoryClipboard(Arc<Mutex<Option<ClipboardContent>>>);

/// An empty clipboard. [`crate::Runtime::use_clipboard`] connects it with a window.
pub fn memory() -> MemoryClipboard {
    MemoryClipboard::default()
}

impl MemoryClipboard {
    pub fn content(&self) -> Option<ClipboardContent> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Another program writes to the clipboard.
    pub fn set_content(&self, content: ClipboardContent) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(content);
    }
}
