//! The cache for rendered effects, groups and finished tiles.
//!
//! Each key is a hash of the content: pixels, masks and parameters. An edit gives a new key,
//! so an old result can never appear in a new document state. After an undo, the old keys are
//! valid again and the old results are available at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use super::super::adjust::PixelAdjustment;
use super::buffer::{Buf, Plane};
use crate::rt_core::raster::Surface;

/// The default memory limit in bytes.
pub const DEFAULT_LIMIT: usize = 384 << 20;

#[derive(Clone)]
pub enum Item {
    /// Coverage of an effect for one tile.
    Plane(Arc<Plane>),
    /// Premultiplied float pixels of a group or of the document for one tile.
    Buf(Arc<Buf>),
    /// Straight 8-bit pixels of the document for one tile.
    Bytes(Arc<Vec<u8>>),
    /// An image that the scene builder makes: a shape, a scaled pattern.
    Surface(Arc<Surface>),
}

impl Item {
    fn bytes(&self) -> usize {
        // The constant covers the entry itself and the allocations.
        160 + match self {
            Item::Plane(p) => p.data.len() * 2,
            Item::Buf(b) => b.bytes(),
            Item::Bytes(b) => b.len(),
            Item::Surface(s) => s.data.len(),
        }
    }
}

/// Adjustments that a key contains as an address. The entry holds the objects, so another
/// object cannot get the same address while the entry exists.
pub type Pins = Vec<Arc<dyn PixelAdjustment>>;

struct Entry {
    item: Item,
    used: u64,
    size: usize,
    _pins: Pins,
}

#[derive(Default)]
struct Inner {
    map: HashMap<u128, Entry>,
    size: usize,
    clock: u64,
    hits: u64,
    misses: u64,
}

pub struct Cache {
    inner: Mutex<Inner>,
    limit: usize,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(DEFAULT_LIMIT)
    }
}

/// Numbers for the UI and for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub limit: usize,
    pub hits: u64,
    pub misses: u64,
}

impl Cache {
    /// A cache with a memory limit. The limit 0 turns the cache off.
    pub fn new(limit: usize) -> Self {
        Self { inner: Mutex::new(Inner::default()), limit }
    }

    pub fn is_on(&self) -> bool {
        self.limit > 0
    }

    // A panic in another thread does not make the map invalid: each change is complete
    // before the lock opens.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, key: u128) -> Option<Item> {
        if !self.is_on() {
            return None;
        }
        let mut c = self.lock();
        c.clock += 1;
        let now = c.clock;
        let found = c.map.get_mut(&key).map(|e| {
            e.used = now;
            e.item.clone()
        });
        if found.is_some() {
            c.hits += 1;
        } else {
            c.misses += 1;
        }
        found
    }

    pub fn put(&self, key: u128, item: Item, pins: Pins) {
        let size = item.bytes();
        if size > self.limit {
            return;
        }
        let mut c = self.lock();
        c.clock += 1;
        let used = c.clock;
        if let Some(old) = c.map.insert(key, Entry { item, used, size, _pins: pins }) {
            c.size -= old.size;
        }
        c.size += size;
        if c.size > self.limit {
            // Remove the oldest entries down to 3/4 of the limit. The sort runs only once for
            // many new entries.
            let mut order: Vec<(u64, u128, usize)> = c.map.iter().map(|(k, e)| (e.used, *k, e.size)).collect();
            order.sort_unstable();
            let target = self.limit / 4 * 3;
            for (_, k, size) in order {
                if c.size <= target {
                    break;
                }
                if c.map.remove(&k).is_some() {
                    c.size -= size;
                }
            }
        }
    }

    pub fn clear(&self) {
        let mut c = self.lock();
        c.map.clear();
        c.size = 0;
    }

    pub fn stats(&self) -> CacheStats {
        let c = self.lock();
        CacheStats { entries: c.map.len(), bytes: c.size, limit: self.limit, hits: c.hits, misses: c.misses }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(n: usize) -> Item {
        Item::Bytes(Arc::new(vec![0; n]))
    }

    #[test]
    fn the_cache_removes_the_oldest_entries_at_the_limit() {
        let c = Cache::new(10_000);
        for k in 0..8u128 {
            c.put(k, bytes(1000), Vec::new());
        }
        assert!(c.get(0).is_some());
        c.put(8, bytes(1000), Vec::new());
        let s = c.stats();
        assert!(s.bytes <= 10_000, "{s:?}");
        assert!(c.get(0).is_some(), "a used entry stays");
        assert!(c.get(1).is_none(), "the oldest entry goes");
        assert!(c.get(8).is_some());
        c.put(9, bytes(20_000), Vec::new());
        assert!(c.get(9).is_none(), "an item above the limit is not stored");
        c.clear();
        assert_eq!((c.stats().entries, c.stats().bytes), (0, 0));
    }

    #[test]
    fn a_limit_of_zero_turns_the_cache_off() {
        let c = Cache::new(0);
        c.put(1, bytes(1), Vec::new());
        assert!(c.get(1).is_none());
        assert!(!c.is_on());
    }
}
